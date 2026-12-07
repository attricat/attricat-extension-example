//! Marketplace exports: Shopify (Admin GraphQL), Amazon (Selling Partner
//! API listings and JSON feeds) and Allegro (product offers), built only on
//! the mediated `attricat:host` APIs. The `export` connector job sends
//! connector page v2 rows with expanded variants to the destination of the
//! job's connection, and the withdrawn feed closes items out. The component
//! never sees a credential: host-managed connections inject tokens and
//! secrets.
//!
//! The destinations are the local mocks in `e2e/marketplace`, not the real
//! services: this shows how an exporter uses the platform, and is not a
//! production integration.

mod allegro;
mod amazon;
mod run;
mod shopify;

use crate::attricat::host::{api, outcomes};
use crate::exports::attricat::host::{
    command_handler::CommandResponse,
    deferrable_operations::{BatchOutcome, OperationRequest},
};
use base64::{Engine as _, engine::general_purpose::STANDARD as BASE64};
use serde_json::{Map, Value, json};

use allegro::allegro_offer;
use amazon::{amazon_attributes, amazon_product_type};

/// The connector job operation every export destination resyncs through.
pub const OPERATION: &str = "export";
/// The `export_mapping` panel's command.
pub const FIELD_MAP_COMMAND: &str = "field-map";
/// The exports' `preview_command`.
pub const PREVIEW_COMMAND: &str = "preview-listing";

/// One batch of an `export` run.
pub fn process_batch(request: &OperationRequest) -> Result<BatchOutcome, Failure> {
    run::process(request)
}

/// Handles the exporter's commands.
pub fn handle_command(handler: &str, payload: &str) -> Result<CommandResponse, String> {
    let payload = parse(payload)?;
    match handler {
        FIELD_MAP_COMMAND => field_map_command(&payload),
        PREVIEW_COMMAND => preview_command(&payload),
        _ => Err("unknown command".into()),
    }
}

pub(super) type Failure = outcomes::Failure;

/// Rows one batch reads; each may become several destination requests.
pub(super) const PAGE_LIMIT: u32 = 8;
/// How long a push holds a record's lease.
pub(super) const LEASE_MS: u64 = 10 * 60 * 1000;
/// Public image links must outlive asynchronous marketplace fetches.
pub(super) const IMAGE_LINK_SECONDS: u64 = 6 * 60 * 60;
pub(super) const FEED_OUTPUT: &str = "listings-feed.json";
pub(super) const FEED_CONTENT_TYPE: &str = "application/json; charset=UTF-8";
pub(super) const ALLEGRO_MEDIA_TYPE: &str = "application/vnd.allegro.public.v1+json";

pub(super) fn parse(value: &str) -> Result<Value, String> {
    serde_json::from_str(value).map_err(|error| error.to_string())
}

pub(super) fn call(operation: &str, request: Value) -> Result<Value, String> {
    parse(&api::call(operation, &request.to_string())?)
}

pub(super) fn fault(message: impl ToString) -> Failure {
    Failure::Fault(message.to_string())
}

pub(super) fn retry(message: impl Into<String>, after_ms: Option<u64>) -> Failure {
    Failure::Retry(outcomes::Retry {
        message: message.into(),
        after_ms,
    })
}

pub(super) fn log(message: &str) {
    let _ = api::log("info", message);
}

/// A tiny stable digest of what a listing sends.
pub(super) fn content_hash(value: &Value) -> String {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in value.to_string().bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0100_0000_01b3);
    }
    format!("{hash:016x}")
}

// ---- brokered HTTP ---------------------------------------------------------

/// What a brokered request ended with.
pub(super) enum Http {
    Response {
        status: u16,
        headers: Value,
        body: Value,
    },
    /// The host's request budget is spent; wait this long.
    RateLimited(u64),
    /// The request may or may not have reached the destination.
    Uncertain,
    /// The connection's token could not be refreshed right now.
    Unavailable(String),
}

pub(super) fn http(
    rule: &str,
    method: &str,
    url: &str,
    connection: Option<&str>,
    headers: Value,
    body: Option<String>,
) -> Result<Http, String> {
    let mut request = json!({
        "host_permission_id": rule,
        "method": method,
        "url": url,
        "headers": headers,
    });
    if let Some(connection) = connection {
        request["connection"] = json!(connection);
    }
    if let Some(body) = body {
        request["body"] = json!(body);
    }
    let response = call("network.request.v2", request)?;
    Ok(match response["outcome"].as_str() {
        Some("response") => {
            let bytes = BASE64
                .decode(response["body_base64"].as_str().unwrap_or_default())
                .unwrap_or_default();
            let text = String::from_utf8_lossy(&bytes).into_owned();
            Http::Response {
                status: response["status"].as_u64().unwrap_or(0) as u16,
                headers: response["headers"].clone(),
                body: serde_json::from_str(&text).unwrap_or(Value::String(text)),
            }
        }
        Some("rate_limited") => {
            Http::RateLimited(response["retry_after_ms"].as_u64().unwrap_or(1000))
        }
        Some("connection_unavailable") => {
            Http::Unavailable(response["message"].as_str().unwrap_or_default().into())
        }
        _ => Http::Uncertain,
    })
}

/// Milliseconds a `Retry-After` header asks for, or a default.
pub(super) fn retry_after(headers: &Value, default: u64) -> u64 {
    headers["retry-after"]
        .as_str()
        .and_then(|value| value.trim().parse::<u64>().ok())
        .map_or(default, |seconds| seconds * 1000)
}

// ---- destinations ------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
pub(super) enum Marketplace {
    Shopify,
    Amazon,
    Allegro,
}

/// The connection a run or command pushes to.
pub(super) struct Target {
    pub(super) marketplace: Marketplace,
    pub(super) connection: String,
    pub(super) parameters: Value,
}

impl Target {
    fn load(connection: &str) -> Result<Self, String> {
        let described = call("connections.get.v1", json!({"connection": connection}))?;
        let marketplace = match described["kind"].as_str() {
            Some("shopify") => Marketplace::Shopify,
            Some("amazon") => Marketplace::Amazon,
            Some("allegro") => Marketplace::Allegro,
            other => return Err(format!("unknown connection kind {other:?}")),
        };
        Ok(Self {
            marketplace,
            connection: connection.into(),
            parameters: described["parameters"].clone(),
        })
    }

    fn parameter(&self, name: &str, default: &str) -> String {
        self.parameters[name].as_str().unwrap_or(default).to_owned()
    }

    fn base(&self) -> String {
        self.parameter(
            "api_base",
            match self.marketplace {
                Marketplace::Shopify => "https://shop.mock.test",
                Marketplace::Amazon => "https://sellingpartnerapi.mock.test",
                Marketplace::Allegro => "https://allegro.mock.test",
            },
        )
    }

    fn connection(&self) -> Option<&str> {
        Some(&self.connection)
    }
}

/// A file a record references, as connector page v2 returns it.
#[derive(Clone)]
pub(super) struct FileRef {
    pub(super) file_id: String,
    pub(super) filename: String,
    pub(super) mime_type: String,
}

#[derive(Clone)]
pub(super) struct Variant {
    pub(super) sku: String,
    pub(super) size: String,
    pub(super) price: Option<f64>,
}

/// What one record exports.
#[derive(Clone)]
pub(super) struct Listing {
    pub(super) record_id: String,
    pub(super) revision: i64,
    pub(super) sku: String,
    pub(super) title: String,
    pub(super) description: String,
    pub(super) price: Option<f64>,
    pub(super) images: Vec<FileRef>,
    pub(super) variants: Vec<Variant>,
}

impl Listing {
    fn from_values(
        record_id: &str,
        revision: i64,
        values: &Value,
        files: &Value,
        related: &Value,
    ) -> Self {
        let text = |name: &str| values[name].as_str().unwrap_or_default().to_owned();
        let images = files["image"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|file| FileRef {
                file_id: file["file_id"].as_str().unwrap_or_default().into(),
                filename: file["filename"].as_str().unwrap_or("image").into(),
                mime_type: file["mime_type"]
                    .as_str()
                    .unwrap_or("application/octet-stream")
                    .into(),
            })
            .collect();
        let variants = related["variants"]
            .as_array()
            .into_iter()
            .flatten()
            // A variant unpublished in the channel is not listed.
            .filter(|variant| variant["published"] != json!(false))
            .map(|variant| Variant {
                sku: variant["values"]["sku"].as_str().unwrap_or_default().into(),
                size: variant["values"]["size"]
                    .as_str()
                    .unwrap_or_default()
                    .into(),
                price: variant["values"]["price"].as_f64(),
            })
            .filter(|variant| !variant.sku.is_empty())
            .collect();
        Self {
            record_id: record_id.into(),
            revision,
            sku: text("sku"),
            title: text("title"),
            description: text("description"),
            price: values["price"].as_f64(),
            images,
            variants,
        }
    }

    fn from_row(row: &Value) -> Self {
        Self::from_values(
            row["record_id"].as_str().unwrap_or_default(),
            row["content_revision"].as_i64().unwrap_or(0),
            &row["values"],
            &row["files"],
            &row["related"],
        )
    }

    fn summary(&self) -> Value {
        json!({
            "sku": self.sku,
            "title": self.title,
            "description": self.description,
            "price": self.price,
            "images": self.images.iter().map(|image| &image.file_id).collect::<Vec<_>>(),
            "variants": self.variants.iter().map(|variant| json!([variant.sku, variant.size, variant.price])).collect::<Vec<_>>(),
        })
    }

    /// The destination's checks, so a preview shows what a push would reject.
    fn issues(&self, marketplace: Marketplace) -> Vec<String> {
        let mut issues = Vec::new();
        if self.sku.is_empty() {
            issues.push("sku is required".to_owned());
        }
        if self.title.trim().is_empty() {
            issues.push("title is required".to_owned());
        }
        if marketplace != Marketplace::Shopify && self.price.is_none() && self.variants.is_empty() {
            issues.push("price is required".to_owned());
        }
        issues
    }
}

/// The result of pushing one listing.
pub(super) enum Pushed {
    Synced {
        external_id: String,
        external_ids: Value,
    },
    Rejected {
        code: String,
        message: String,
    },
    /// An asynchronous command was accepted; poll `operation`.
    Pending {
        operation: Value,
    },
    Throttled(u64),
    Uncertain,
}

pub(super) fn price_text(price: Option<f64>) -> String {
    format!("{:.2}", price.unwrap_or_default())
}

/// A public, expiring link to a record file for a destination that fetches
/// media itself; `None` when the deployment does not offer links.
pub(super) fn image_link(listing: &Listing) -> Option<String> {
    let image = listing.images.first()?;
    call(
        "files.link.v1",
        json!({"file_id": image.file_id, "record_id": listing.record_id, "expires_in_seconds": IMAGE_LINK_SECONDS}),
    )
    .ok()
    .and_then(|link| link["url"].as_str().map(str::to_owned))
}

/// Maps a response that is not a success to a push result or batch failure.
pub(super) fn unsuccessful(status: u16, headers: &Value, body: &Value) -> Result<Pushed, Failure> {
    match status {
        429 => Ok(Pushed::Throttled(retry_after(headers, 2000))),
        500..=599 => Err(retry(
            format!("destination returned HTTP {status}"),
            Some(retry_after(headers, 2000)),
        )),
        401 | 403 => Err(retry("destination rejected the credentials", Some(5000))),
        _ => Ok(Pushed::Rejected {
            code: format!("http_{status}"),
            message: body.to_string().chars().take(512).collect(),
        }),
    }
}

pub(super) fn handle(
    result: Result<Http, String>,
) -> Result<Result<(u16, Value, Value), Pushed>, Failure> {
    match result.map_err(fault)? {
        Http::Response {
            status,
            headers,
            body,
        } => Ok(Ok((status, headers, body))),
        Http::RateLimited(after) => Ok(Err(Pushed::Throttled(after))),
        Http::Uncertain => Ok(Err(Pushed::Uncertain)),
        Http::Unavailable(message) => Err(retry(message, Some(10_000))),
    }
}

// ---- preview -------------------------------------------------------------------

/// A record's listing from its saved values, for previews outside a run.
fn read_listing(record_id: &str) -> Result<Listing, String> {
    let response = api::read(&api::ReadRequest::Record(api::RecordReference {
        record_id: record_id.into(),
    }))?;
    let record = parse(&response.record)?;
    let blueprint = parse(&response.blueprint)?;
    let values = parse(&response.direct_values)?;
    let mut by_code = Map::new();
    for attribute in blueprint["attributes"].as_array().into_iter().flatten() {
        if let Some(value) = values.as_array().into_iter().flatten().find(|value| {
            value["attribute_id"] == attribute["id"]
                && value["relationship_target_record_id"].is_null()
        }) {
            by_code.insert(
                attribute["code"].as_str().unwrap_or_default().into(),
                value["value"].clone(),
            );
        }
    }
    Ok(Listing::from_values(
        record_id,
        record["content_revision"].as_i64().unwrap_or(0),
        &Value::Object(by_code),
        &json!({}),
        &json!({}),
    ))
}

/// Reads or saves the mapping the `export_mapping` panel edits. The panel
/// sends `{export_id}` to read, or `{export_id, product_type}` to save; an
/// invalid product type is reported in the response, not as an error, so the
/// panel can show it.
fn field_map_command(payload: &Value) -> Result<CommandResponse, String> {
    let export_id = payload["export_id"].as_str().unwrap_or_default();
    if !matches!(export_id, "shopify" | "amazon" | "allegro") {
        return Err("unknown export destination".into());
    }
    let key = format!("field-map:{export_id}");
    let response = match payload.get("product_type").and_then(Value::as_str) {
        Some(product_type)
            if product_type.is_empty()
                || (product_type.len() <= 64
                    && product_type.bytes().all(|byte| {
                        byte.is_ascii_uppercase() || byte.is_ascii_digit() || byte == b'_'
                    })) =>
        {
            call(
                "storage.set.v1",
                json!({"key": key, "value": {"version": 1, "product_type": product_type}}),
            )?;
            json!({"product_type": product_type, "saved": true})
        }
        Some(_) => json!({"error": "Use 1 to 64 capital letters, digits or underscores."}),
        None => {
            let stored = call("storage.get.v1", json!({"key": key}))?;
            json!({"product_type": stored["value"]["product_type"].as_str().unwrap_or_default()})
        }
    };
    Ok(CommandResponse {
        payload: response.to_string(),
    })
}

/// The payload a push would send and the destination's checks, without
/// pushing.
fn preview_command(payload: &Value) -> Result<CommandResponse, String> {
    let listing = read_listing(payload["record_id"].as_str().unwrap_or_default())?;
    let marketplace = match payload["export_id"].as_str() {
        Some("amazon") => Marketplace::Amazon,
        Some("allegro") => Marketplace::Allegro,
        _ => Marketplace::Shopify,
    };
    let target = Target {
        marketplace,
        connection: payload["connection"].as_str().unwrap_or_default().into(),
        parameters: payload["connection"]
            .as_str()
            .and_then(|connection| Target::load(connection).ok())
            .map_or(json!({}), |target| target.parameters),
    };
    let destination_payload = match marketplace {
        Marketplace::Shopify => json!({
            "title": listing.title,
            "handle": listing.sku.to_ascii_lowercase(),
            "descriptionHtml": listing.description,
            "variants": [{"sku": listing.sku, "price": price_text(listing.price)}],
        }),
        Marketplace::Amazon => json!({
            "sku": listing.sku,
            "productType": amazon_product_type(),
            "attributes": amazon_attributes(&target, &listing, None, None),
        }),
        Marketplace::Allegro => allegro_offer(&target, &listing),
    };
    Ok(CommandResponse {
        payload: json!({"payload": destination_payload, "issues": listing.issues(marketplace)})
            .to_string(),
    })
}
