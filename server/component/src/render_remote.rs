//! `render-remote`: sets a one-page PDF for a record on an external render
//! service (attricat-render's `POST /v1/render`) and keeps it, without the
//! PDF passing through this component (host API 1.7).
//!
//! The service's origin is the `render_url` configuration field, reached
//! through the optional `render-service` host permission, which an
//! administrator approves for that exact host and port. The bearer token is
//! the `render-token` secret.

use serde_json::{Value, json};

use crate::attricat::host::{api, artifacts, outcomes::Failure, transfer};
use crate::exports::attricat::host::deferrable_operations::{BatchOutcome, OperationRequest};

pub const OPERATION: &str = "render-remote";
const HOST_PERMISSION: &str = "render-service";
const TOKEN_SECRET: &str = "render-token";
const REQUEST_OUTPUT: &str = "render-request.json";
const PDF_OUTPUT: &str = "rendered.pdf";
const RENDER_PATH: &str = "/v1/render";
/// HTTP 200, the service's answer with the PDF.
const OK: u64 = 200;

fn fault(message: impl Into<String>) -> Failure {
    Failure::Fault(message.into())
}

/// The render job: a page that names the record, from its values file.
fn job(record_id: &str) -> Value {
    json!({
        "documents": [{
            "source": {"main": "main.typ", "files": {"main.typ":
                "#let values = json(\"values.json\")\n= Datasheet\nRecord #values.record_id"}},
            "data": {"values.json": {"record_id": record_id}}
        }],
        "output": {"format": "pdf", "title": "Datasheet"}
    })
}

pub fn process_batch(request: &OperationRequest) -> Result<BatchOutcome, Failure> {
    let input: Value = serde_json::from_str(&request.input).map_err(|_| fault("invalid input"))?;
    let configuration: Value = serde_json::from_str(&request.configuration).unwrap_or(Value::Null);
    let record_id = input["record_id"]
        .as_str()
        .ok_or_else(|| fault("record_id is required"))?;
    let attribute = input["attribute_code"]
        .as_str()
        .ok_or_else(|| fault("attribute_code is required"))?;
    let origin = configuration["render_url"]
        .as_str()
        .ok_or_else(|| fault("set render_url in the configuration"))?
        .trim_end_matches('/');

    artifacts::append_output(
        REQUEST_OUTPUT,
        "application/json",
        &request.batch_key,
        job(record_id).to_string().as_bytes(),
    )
    .map_err(fault)?;
    let request_artifact = artifacts::finalize_output(REQUEST_OUTPUT).map_err(fault)?;
    // The exchange key is the run and record, so a replayed batch returns
    // the PDF it already received instead of rendering again.
    let exchanged = transfer::exchange_v1(
        &json!({
            "host_permission_id": HOST_PERMISSION,
            "url": format!("{origin}{RENDER_PATH}"),
            "method": "POST",
            "artifact_id": request_artifact,
            "exchange_key": format!("render-{record_id}"),
            "secret_headers": [{"secret": TOKEN_SECRET, "header": "authorization", "prefix": "Bearer "}]
        })
        .to_string(),
    )
    .map_err(fault)?;
    let exchanged: Value =
        serde_json::from_str(&exchanged).map_err(|_| fault("invalid exchange"))?;
    let mut progress = json!({"exchange": exchanged});
    if exchanged["outcome"] == "response" && exchanged["status"].as_u64() == Some(OK) {
        let pdf = exchanged["artifact_id"]
            .as_str()
            .ok_or_else(|| fault("the service answered with no document"))?;
        progress["output"] = json!(artifacts::publish_input(pdf, PDF_OUTPUT).map_err(fault)?);
        let attached = api::call(
            "files.attach.v1",
            &json!({"record_id": record_id, "attribute_code": attribute,
                    "artifact_id": pdf, "filename": PDF_OUTPUT})
            .to_string(),
        )
        .map_err(fault)?;
        progress["attached"] = serde_json::from_str(&attached).unwrap_or(Value::Null);
    }
    Ok(BatchOutcome {
        checkpoint: "{}".into(),
        progress: progress.to_string(),
        done: true,
        resume_after_ms: None,
    })
}
