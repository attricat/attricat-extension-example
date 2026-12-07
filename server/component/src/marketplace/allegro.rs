//! Allegro REST: product offers through asynchronous offer commands.

use super::*;

pub(super) fn allegro_headers() -> Value {
    json!({"accept": ALLEGRO_MEDIA_TYPE, "content-type": ALLEGRO_MEDIA_TYPE})
}

pub(super) fn allegro_offer(target: &Target, listing: &Listing) -> Value {
    let images: Vec<String> = image_link(listing).into_iter().collect();
    let price = listing
        .price
        .or_else(|| listing.variants.iter().find_map(|variant| variant.price));
    json!({
        "name": listing.title,
        "productSet": [{"product": {"name": listing.title, "images": images}}],
        "external": {"id": listing.sku},
        "sellingMode": {"format": "BUY_NOW", "price": price.map(|price| json!({"amount": price_text(Some(price)), "currency": target.parameter("currency", "PLN")}))},
        "stock": {"available": listing.variants.len().max(1) * 10},
        "description": {"sections": [{"items": [{"type": "TEXT", "content": format!("<p>{}</p>", listing.description)}]}]},
        "publication": {"status": "ACTIVE"},
    })
}

/// Creates an offer, or updates the one the mapping already names.
pub(super) fn allegro_submit(
    target: &Target,
    listing: &Listing,
    existing: Option<&str>,
) -> Result<Pushed, Failure> {
    let (method, url) = match existing {
        Some(id) => (
            "PATCH",
            format!("{}/sale/product-offers/{id}", target.base()),
        ),
        None => ("POST", format!("{}/sale/product-offers", target.base())),
    };
    let response = handle(http(
        "allegro-api",
        method,
        &url,
        target.connection(),
        allegro_headers(),
        Some(allegro_offer(target, listing).to_string()),
    ))?;
    let (status, headers, body) = match response {
        Ok(response) => response,
        Err(pushed) => return Ok(pushed),
    };
    match status {
        200 | 201 => {
            let id = body["id"]
                .as_str()
                .or(existing)
                .unwrap_or_default()
                .to_owned();
            Ok(Pushed::Synced {
                external_ids: json!({"offer": id}),
                external_id: id,
            })
        }
        202 => Ok(Pushed::Pending {
            operation: json!({"offer_id": body["id"], "location": headers["location"], "after_ms": retry_after(&headers, 1000)}),
        }),
        422 | 400 => Ok(Pushed::Rejected {
            code: "allegro_validation".into(),
            message: body["errors"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|error| error["message"].as_str())
                .collect::<Vec<_>>()
                .join("; "),
        }),
        _ => unsuccessful(status, &headers, &body),
    }
}

/// Polls an offer command. `Ok(None)` while it is still running.
pub(super) fn allegro_poll(target: &Target, operation: &Value) -> Result<Option<Pushed>, Failure> {
    let Some(location) = operation["location"].as_str() else {
        return Ok(Some(Pushed::Uncertain));
    };
    let response = handle(http(
        "allegro-api",
        "GET",
        location,
        target.connection(),
        allegro_headers(),
        None,
    ))?;
    let (status, headers, body) = match response {
        Ok(response) => response,
        Err(Pushed::Throttled(_)) => return Ok(None),
        Err(pushed) => return Ok(Some(pushed)),
    };
    let offer_id = operation["offer_id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    Ok(match status {
        202 => None,
        // A finished command redirects to the offer; the broker returns the
        // redirect instead of following it.
        303 | 200 | 201 => Some(Pushed::Synced {
            external_ids: json!({"offer": offer_id}),
            external_id: offer_id,
        }),
        _ => Some(unsuccessful(status, &headers, &body)?),
    })
}

/// After an uncertain submission, look the offer up by the listing's SKU.
pub(super) fn allegro_lookup(target: &Target, sku: &str) -> Result<Option<String>, Failure> {
    match handle(http(
        "allegro-api",
        "GET",
        &format!("{}/sale/offers?external.id={sku}", target.base()),
        target.connection(),
        allegro_headers(),
        None,
    ))? {
        Ok((200, _, body)) => Ok(body["offers"][0]["id"].as_str().map(str::to_owned)),
        _ => Err(retry("offer lookup did not complete", Some(5000))),
    }
}

pub(super) fn allegro_withdraw(target: &Target, mapping: &Value) -> Result<(), Failure> {
    let Some(id) = mapping["external_id"].as_str() else {
        return Ok(());
    };
    match handle(http(
        "allegro-api",
        "PATCH",
        &format!("{}/sale/product-offers/{id}", target.base()),
        target.connection(),
        allegro_headers(),
        Some(json!({"publication": {"status": "ENDED"}}).to_string()),
    ))? {
        Ok((200 | 404, _, _)) => Ok(()),
        _ => Err(retry("offer could not be ended", Some(5000))),
    }
}
