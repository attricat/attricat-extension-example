//! Shopify Admin GraphQL: products with variants, staged media uploads.

use super::*;
use crate::attricat::host::transfer;

pub(super) fn shopify_graphql(
    target: &Target,
    query: &str,
    variables: Value,
) -> Result<Http, String> {
    let version = target.parameter("api_version", "2026-10");
    http(
        "shopify-admin",
        "POST",
        &format!("{}/admin/api/{version}/graphql.json", target.base()),
        target.connection(),
        json!({"content-type": "application/json"}),
        Some(json!({"query": query, "variables": variables}).to_string()),
    )
}

/// Uploads a record image through a staged upload: Shopify hands out a
/// signed form target; the host posts the record file to it directly.
pub(super) fn shopify_stage_image(
    target: &Target,
    listing: &Listing,
    image: &FileRef,
) -> Result<Option<String>, Failure> {
    let staged = match handle(shopify_graphql(
        target,
        "mutation stagedUploadsCreate($input: [StagedUploadInput!]!) { stagedUploadsCreate(input: $input) { stagedTargets { url resourceUrl parameters { name value } } userErrors { field message } } }",
        json!({"input": [{"filename": image.filename, "mimeType": image.mime_type, "resource": "IMAGE", "httpMethod": "POST"}]}),
    ))? {
        Ok((200, _, body)) => body,
        _ => return Ok(None),
    };
    let staged_target = &staged["data"]["stagedUploadsCreate"]["stagedTargets"][0];
    let opened = parse(
        &transfer::open_record_file(
            &json!({"record_id": listing.record_id, "file_id": image.file_id}).to_string(),
        )
        .map_err(fault)?,
    )
    .map_err(fault)?;
    let fields: Vec<Value> = staged_target["parameters"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|parameter| json!({"name": parameter["name"], "value": parameter["value"]}))
        .collect();
    let delivered = parse(
        &transfer::deliver_output_v2(
            &json!({
                "host_permission_id": "shopify-staged",
                "url": staged_target["url"],
                "method": "POST",
                "artifact_id": opened["artifact_id"],
                "delivery_key": format!("image-{}-{}", image.file_id, listing.revision),
                "headers": {"content-type": image.mime_type},
                "multipart": {"fields": fields, "file_field": "file", "filename": image.filename},
            })
            .to_string(),
        )
        .map_err(fault)?,
    )
    .map_err(fault)?;
    Ok((delivered["outcome"] == "succeeded")
        .then(|| staged_target["resourceUrl"].as_str().map(str::to_owned))
        .flatten())
}

pub(super) fn shopify_push(target: &Target, listing: &Listing) -> Result<Pushed, Failure> {
    let mut files = Vec::new();
    for image in &listing.images {
        if let Some(source) = shopify_stage_image(target, listing, image)? {
            files.push(json!({"originalSource": source, "contentType": "IMAGE"}));
        }
    }
    let (options, variants) = if listing.variants.is_empty() {
        (
            json!([{"name": "Title", "values": [{"name": "Default Title"}]}]),
            json!([{"optionValues": [{"optionName": "Title", "name": "Default Title"}], "price": price_text(listing.price), "sku": listing.sku}]),
        )
    } else {
        (
            json!([{"name": "Size", "values": listing.variants.iter().map(|variant| json!({"name": variant.size})).collect::<Vec<_>>()}]),
            Value::Array(
                listing
                    .variants
                    .iter()
                    .map(|variant| json!({"optionValues": [{"optionName": "Size", "name": variant.size}], "price": price_text(variant.price.or(listing.price)), "sku": variant.sku}))
                    .collect(),
            ),
        )
    };
    let handle_name = listing.sku.to_ascii_lowercase();
    let response = handle(shopify_graphql(
        target,
        "mutation productSet($input: ProductSetInput!, $identifier: ProductSetIdentifiers) { productSet(input: $input, identifier: $identifier, synchronous: true) { product { id variants(first: 100) { nodes { id sku } } } userErrors { field message code } } }",
        // Upserting by handle makes a repeated push idempotent.
        json!({
            "identifier": {"handle": handle_name},
            "input": {
                "title": listing.title,
                "handle": handle_name,
                "descriptionHtml": listing.description,
                "status": "ACTIVE",
                "productOptions": options,
                "variants": variants,
                "files": files,
            },
        }),
    ))?;
    let (status, headers, body) = match response {
        Ok(response) => response,
        Err(pushed) => return Ok(pushed),
    };
    if status != 200 {
        return unsuccessful(status, &headers, &body);
    }
    let result = &body["data"]["productSet"];
    if let Some(errors) = result["userErrors"]
        .as_array()
        .filter(|errors| !errors.is_empty())
    {
        return Ok(Pushed::Rejected {
            code: errors[0]["code"]
                .as_str()
                .unwrap_or("user_error")
                .to_owned(),
            message: errors
                .iter()
                .filter_map(|error| error["message"].as_str())
                .collect::<Vec<_>>()
                .join("; "),
        });
    }
    let id = result["product"]["id"]
        .as_str()
        .unwrap_or_default()
        .to_owned();
    let variants: Map<String, Value> = result["product"]["variants"]["nodes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|node| Some((node["sku"].as_str()?.to_owned(), node["id"].clone())))
        .collect();
    Ok(Pushed::Synced {
        external_ids: json!({"product": id, "variants": variants, "handle": handle_name, "media": files.len()}),
        external_id: id,
    })
}

pub(super) fn shopify_withdraw(target: &Target, mapping: &Value) -> Result<(), Failure> {
    let Some(id) = mapping["external_id"].as_str() else {
        return Ok(());
    };
    handle(shopify_graphql(
        target,
        "mutation productDelete($input: ProductDeleteInput!) { productDelete(input: $input) { deletedProductId userErrors { message } } }",
        json!({"input": {"id": id}}),
    ))?
    .map(drop)
    .map_err(|_| retry("product deletion did not complete", Some(5000)))
}
