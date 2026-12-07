//! Amazon Selling Partner API: single listings items and the JSON listings
//! feed, with Login with Amazon tokens and S3 feed documents.

use super::run::{commit, release};
use super::*;
use crate::attricat::host::{artifacts, transfer};

pub(super) fn amazon_attributes(
    target: &Target,
    listing: &Listing,
    variant: Option<&Variant>,
    image: Option<&str>,
) -> Value {
    let marketplace = target.parameter("marketplace_id", "A1PA6795UKMFR9");
    let currency = target.parameter("currency", "EUR");
    let mut attributes = json!({
        "item_name": [{"value": listing.title, "marketplace_id": marketplace}],
        "product_description": [{"value": listing.description, "marketplace_id": marketplace}],
    });
    if listing.title.is_empty() {
        attributes["item_name"] = json!([]);
    }
    let price = variant.and_then(|variant| variant.price).or(listing.price);
    if (variant.is_some() || listing.variants.is_empty())
        && let Some(price) = price
    {
        attributes["purchasable_offer"] = json!([{"currency": currency, "marketplace_id": marketplace, "our_price": [{"schedule": [{"value_with_tax": price}]}]}]);
    }
    if let Some(image) = image {
        attributes["main_product_image_locator"] =
            json!([{"media_location": image, "marketplace_id": marketplace}]);
    }
    match variant {
        Some(variant) => {
            attributes["parentage_level"] =
                json!([{"value": "child", "marketplace_id": marketplace}]);
            attributes["child_parent_sku_relationship"] = json!([{"child_relationship_type": "variation", "parent_sku": listing.sku, "marketplace_id": marketplace}]);
            attributes["size"] = json!([{"value": variant.size, "marketplace_id": marketplace}]);
            attributes["variation_theme"] = json!([{"name": "SIZE_NAME"}]);
        }
        None if !listing.variants.is_empty() => {
            attributes["parentage_level"] =
                json!([{"value": "parent", "marketplace_id": marketplace}]);
            attributes["variation_theme"] = json!([{"name": "SIZE_NAME"}]);
            // A parent is not buyable itself; the mock still wants an offer.
            attributes["purchasable_offer"] = json!([{"currency": currency, "marketplace_id": marketplace, "our_price": [{"schedule": [{"value_with_tax": price.or_else(|| listing.variants.iter().find_map(|variant| variant.price)).unwrap_or_default()}]}]}]);
        }
        None => {}
    }
    attributes
}

/// Every listing item a record becomes: its own SKU, then its variants.
pub(super) fn amazon_items(
    target: &Target,
    listing: &Listing,
    image: Option<&str>,
) -> Vec<(String, Value)> {
    let mut items = vec![(
        listing.sku.clone(),
        amazon_attributes(target, listing, None, image),
    )];
    for variant in &listing.variants {
        items.push((
            variant.sku.clone(),
            amazon_attributes(target, listing, Some(variant), image),
        ));
    }
    items
}

pub(super) fn amazon_listing_url(target: &Target, sku: &str) -> String {
    format!(
        "{}/listings/2021-08-01/items/{}/{sku}?marketplaceIds={}&issueLocale=en_US",
        target.base(),
        target.parameter("seller_id", "A1SELLER"),
        target.parameter("marketplace_id", "A1PA6795UKMFR9"),
    )
}

/// The Amazon product type an operator chose in the `export_mapping` panel,
/// which keeps it in extension storage under `field-map:amazon`.
pub(super) fn amazon_product_type() -> String {
    call("storage.get.v1", json!({"key": "field-map:amazon"}))
        .ok()
        .and_then(|entry| entry["value"]["product_type"].as_str().map(str::to_owned))
        .filter(|value| !value.is_empty())
        .unwrap_or_else(|| "PRODUCT".into())
}

pub(super) fn amazon_push(target: &Target, listing: &Listing) -> Result<Pushed, Failure> {
    let image = image_link(listing);
    let mut skus = Vec::new();
    for (sku, attributes) in amazon_items(target, listing, image.as_deref()) {
        let response = handle(http(
            "amazon-sp",
            "PUT",
            &amazon_listing_url(target, &sku),
            target.connection(),
            json!({"content-type": "application/json"}),
            Some(json!({"productType": amazon_product_type(), "requirements": "LISTING", "attributes": attributes}).to_string()),
        ))?;
        let (status, headers, body) = match response {
            Ok(response) => response,
            Err(pushed) => return Ok(pushed),
        };
        if status != 200 {
            return unsuccessful(status, &headers, &body);
        }
        if body["status"] == "INVALID" {
            let issues = body["issues"].as_array().cloned().unwrap_or_default();
            return Ok(Pushed::Rejected {
                code: issues
                    .first()
                    .and_then(|issue| issue["code"].as_str())
                    .unwrap_or("INVALID")
                    .to_owned(),
                message: issues
                    .iter()
                    .filter_map(|issue| issue["message"].as_str())
                    .map(|message| format!("{sku}: {message}"))
                    .collect::<Vec<_>>()
                    .join("; "),
            });
        }
        skus.push(sku);
    }
    Ok(Pushed::Synced {
        external_id: listing.sku.clone(),
        external_ids: json!({"skus": skus, "image": image.is_some()}),
    })
}

/// After an uncertain push, Amazon has no idempotency key: look the SKU up.
pub(super) fn amazon_exists(target: &Target, sku: &str) -> Result<bool, Failure> {
    match handle(http(
        "amazon-sp",
        "GET",
        &amazon_listing_url(target, sku),
        target.connection(),
        json!({}),
        None,
    ))? {
        Ok((200, _, _)) => Ok(true),
        Ok((404, _, _)) => Ok(false),
        _ => Err(retry("listing lookup did not complete", Some(5000))),
    }
}

pub(super) fn amazon_withdraw(target: &Target, mapping: &Value) -> Result<(), Failure> {
    for sku in mapping["external_ids"]["skus"]
        .as_array()
        .into_iter()
        .flatten()
    {
        let sku = sku.as_str().unwrap_or_default();
        match handle(http(
            "amazon-sp",
            "DELETE",
            &amazon_listing_url(target, sku),
            target.connection(),
            json!({}),
            None,
        ))? {
            Ok((200 | 404, _, _)) => {}
            _ => return Err(retry("listing deletion did not complete", Some(5000))),
        }
    }
    Ok(())
}

pub(super) fn sp_api(
    target: &Target,
    method: &str,
    path: &str,
    body: Option<Value>,
) -> Result<Result<(u16, Value, Value), Pushed>, Failure> {
    handle(http(
        "amazon-sp",
        method,
        &format!("{}{path}", target.base()),
        target.connection(),
        json!({"content-type": "application/json"}),
        body.map(|body| body.to_string()),
    ))
}

// ---- Amazon JSON listings feed -------------------------------------------------

/// Adds a record's items to the run's feed document. The lease is released;
/// the revision guard keeps a late result from replacing a newer push.
pub(super) fn feed_row(
    target: &Target,
    listing: &Listing,
    hash: &str,
    lease: &Value,
    checkpoint: &mut Value,
) -> Result<Option<u64>, Failure> {
    release(target, &listing.record_id, lease);
    let image = image_link(listing);
    let mut messages = checkpoint["feed_batch"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let mut ids = Vec::new();
    for (sku, attributes) in amazon_items(target, listing, image.as_deref()) {
        let id = checkpoint["feed_messages"].as_u64().unwrap_or(0) + 1;
        checkpoint["feed_messages"] = json!(id);
        ids.push(id);
        messages.push(json!({"messageId": id, "sku": sku, "operationType": "UPDATE", "productType": amazon_product_type(), "requirements": "LISTING", "attributes": attributes}));
    }
    checkpoint["feed_batch"] = Value::Array(messages);
    call(
        "storage.set.v1",
        json!({"key": format!("feed:{}:{}", checkpoint["run"].as_str().unwrap_or_default(), listing.record_id), "value": {
            "record_id": listing.record_id, "revision": listing.revision, "hash": hash, "sku": listing.sku,
            "messages": ids, "skus": amazon_items(target, listing, None).into_iter().map(|(sku, _)| sku).collect::<Vec<_>>(),
        }}),
    )
    .map_err(fault)?;
    let value = checkpoint["stats"]["queued"].as_u64().unwrap_or(0) + 1;
    checkpoint["stats"]["queued"] = json!(value);
    Ok(None)
}

/// Appends this batch's feed messages to the staged feed document.
pub(super) fn flush_feed(
    target: &Target,
    batch_key: &str,
    checkpoint: &mut Value,
    closing: bool,
) -> Result<(), Failure> {
    let messages = checkpoint["feed_batch"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    let started = checkpoint["feed_started"] == json!(true);
    if messages.is_empty() && !(closing && started) {
        return Ok(());
    }
    let mut chunk = String::new();
    if !started {
        chunk.push_str(&format!(
            "{{\"header\":{{\"sellerId\":\"{}\",\"version\":\"2.0\",\"issueLocale\":\"en_US\"}},\"messages\":[",
            target.parameter("seller_id", "A1SELLER")
        ));
        checkpoint["feed_started"] = json!(true);
    }
    for (index, message) in messages.iter().enumerate() {
        if started || index > 0 {
            chunk.push(',');
        }
        chunk.push_str(&message.to_string());
    }
    if closing {
        chunk.push_str("]}");
    }
    artifacts::append_output(FEED_OUTPUT, "application/json", batch_key, chunk.as_bytes())
        .map_err(fault)?;
    checkpoint["feed_batch"] = json!([]);
    Ok(())
}

/// Uploads the finished feed document to its presigned URL and creates the
/// feed. Returns the feed ID.
pub(super) fn submit_feed(
    target: &Target,
    request: &OperationRequest,
    checkpoint: &mut Value,
) -> Result<Option<String>, Failure> {
    flush_feed(target, &request.batch_key, checkpoint, true)?;
    if checkpoint["feed_started"] != json!(true) {
        return Ok(None);
    }
    let artifact_id = artifacts::finalize_output(FEED_OUTPUT).map_err(fault)?;
    let document = match sp_api(
        target,
        "POST",
        "/feeds/2021-06-30/documents",
        Some(json!({"contentType": FEED_CONTENT_TYPE})),
    )? {
        Ok((201 | 200, _, body)) => body,
        Ok((status, _, _)) => {
            return Err(retry(
                format!("feed document creation returned {status}"),
                Some(5000),
            ));
        }
        Err(_) => return Err(retry("feed document creation did not complete", Some(5000))),
    };
    // The presigned PUT is signed for the exact content type and carries no
    // idempotency key; a PUT to the same URL is idempotent anyway.
    let delivered = parse(
        &transfer::deliver_output_v2(
            &json!({
                "host_permission_id": "amazon-s3",
                "url": document["url"],
                "method": "PUT",
                "artifact_id": artifact_id,
                "delivery_key": format!("feed-{}", document["feedDocumentId"].as_str().unwrap_or_default().chars().rev().take(40).collect::<String>()),
                "headers": {"content-type": FEED_CONTENT_TYPE},
            })
            .to_string(),
        )
        .map_err(fault)?,
    )
    .map_err(fault)?;
    if delivered["outcome"] != "succeeded" {
        return Err(fault(format!("feed upload failed: {delivered}")));
    }
    let created = match sp_api(
        target,
        "POST",
        "/feeds/2021-06-30/feeds",
        Some(json!({
            "feedType": "JSON_LISTINGS_FEED",
            "marketplaceIds": [target.parameter("marketplace_id", "A1PA6795UKMFR9")],
            "inputFeedDocumentId": document["feedDocumentId"],
        })),
    )? {
        Ok((200..=202, _, body)) => body,
        _ => return Err(retry("feed creation did not complete", Some(5000))),
    };
    Ok(created["feedId"].as_str().map(str::to_owned))
}

/// Polls the feed; once it is done, reads the result document and records
/// every queued record's outcome. `Ok(false)` while it is processing.
pub(super) fn finish_feed(
    target: &Target,
    feed_id: &str,
    run_id: &str,
    checkpoint: &mut Value,
) -> Result<bool, Failure> {
    let feed = match sp_api(
        target,
        "GET",
        &format!("/feeds/2021-06-30/feeds/{feed_id}"),
        None,
    )? {
        Ok((200, _, body)) => body,
        _ => return Ok(false),
    };
    if feed["processingStatus"] != "DONE" {
        return Ok(false);
    }
    let result_id = feed["resultFeedDocumentId"].as_str().unwrap_or_default();
    let document = match sp_api(
        target,
        "GET",
        &format!("/feeds/2021-06-30/documents/{result_id}"),
        None,
    )? {
        Ok((200, _, body)) => body,
        _ => return Ok(false),
    };
    let fetched = parse(
        &transfer::fetch_input_v2(
            &json!({
                "host_permission_id": "amazon-s3",
                "url": document["url"],
                "transfer_key": format!("result-{feed_id}"),
                "offset": 0,
                "max_bytes": 1_048_576,
            })
            .to_string(),
        )
        .map_err(fault)?,
    )
    .map_err(fault)?;
    let handle = artifacts::open_input(fetched["artifact_id"].as_str().unwrap_or_default())
        .map_err(fault)?;
    let mut bytes = Vec::new();
    loop {
        let chunk = artifacts::read(&handle, 65536).map_err(fault)?;
        if chunk.is_empty() {
            break;
        }
        bytes.extend(chunk);
    }
    let result: Value = serde_json::from_slice(&bytes).map_err(fault)?;
    let issues = result["issues"].as_array().cloned().unwrap_or_default();
    let mut cursor: Option<String> = None;
    loop {
        let page = call(
            "storage.list.v1",
            json!({"prefix": format!("feed:{run_id}:"), "cursor": cursor, "limit": 100}),
        )
        .map_err(fault)?;
        for entry in page["entries"].as_array().into_iter().flatten() {
            let queued = &entry["value"];
            let ids = queued["messages"].as_array().cloned().unwrap_or_default();
            let problems: Vec<&Value> = issues
                .iter()
                .filter(|issue| ids.contains(&issue["messageId"]))
                .collect();
            let record_id = queued["record_id"].as_str().unwrap_or_default();
            let update = if problems.is_empty() {
                json!({"status": "synced", "record_revision": queued["revision"], "external_id": queued["sku"],
                       "external_ids": {"skus": queued["skus"], "feed": feed_id}, "content_hash": queued["hash"]})
            } else {
                json!({"status": "rejected", "record_revision": queued["revision"], "error": {
                    "code": problems[0]["code"], "message": problems.iter().filter_map(|issue| issue["message"].as_str()).collect::<Vec<_>>().join("; "),
                    "feed": feed_id}})
            };
            // A newer revision synced meanwhile wins; a conflict is not an error.
            match commit(target, record_id, None, update) {
                Ok(_) => {
                    let name = if problems.is_empty() {
                        "synced"
                    } else {
                        "rejected"
                    };
                    let value = checkpoint["stats"][name].as_u64().unwrap_or(0) + 1;
                    checkpoint["stats"][name] = json!(value);
                }
                Err(_) => {
                    let value = checkpoint["stats"]["superseded"].as_u64().unwrap_or(0) + 1;
                    checkpoint["stats"]["superseded"] = json!(value);
                }
            }
            call("storage.delete.v1", json!({"key": entry["key"]})).map_err(fault)?;
        }
        cursor = page["cursor"].as_str().map(str::to_owned);
        if cursor.is_none() {
            break;
        }
    }
    Ok(true)
}
