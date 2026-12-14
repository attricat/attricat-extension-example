//! Attricat example extension: context-aware computed numeric attributes and
//! PDF documents.
//!
//! One component on the `attricat:host@1.7.0` ABI exports the four
//! interfaces of the `webhook-extension` world:
//!
//! - `event-handler`: the `record.updated.v1` handler, with the delivery's
//!   source and typed outcomes ([`handler`]).
//! - `command-handler`: the client commands ([`handler`]), including the
//!   `formula-preview` form assist ([`form_assist`]).
//! - `deferrable-operations`: the interactive `recalculate-selection`
//!   ([`operation`]) and `generate-documents` ([`documents`]) operations,
//!   and the `export` connector job that publishes listings to Shopify,
//!   Amazon and Allegro ([`marketplace`]).
//! - `webhook-receiver`: the `external-values` inbound webhook, whose kept
//!   payloads the event handler writes into the catalog ([`webhook`]).
//!
//! Formula logic is host-independent ([`formulas`]); extension-owned state lives
//! in `storage.extension` ([`activity`]); host calls are wrapped in [`host`].

wit_bindgen::generate!({
    path: "wit",
    world: "webhook-extension",
});

mod activity;
mod documents;
mod form_assist;
mod formulas;
mod handler;
mod host;
mod marketplace;
mod operation;
mod render_remote;
mod webhook;

use attricat::host::api::Event;
use attricat::host::outcomes::{Failure, Retry};
use exports::attricat::host::{
    command_handler::{CommandRequest, CommandResponse},
    deferrable_operations::{BatchOutcome, OperationRequest},
    event_handler::Delivery,
    webhook_receiver::{WebhookOutcome, WebhookRequest},
};

/// Host call failures are temporary: the host retries the delivery or batch
/// with backoff instead of quarantining the installation.
impl From<String> for Failure {
    fn from(message: String) -> Self {
        Failure::Retry(Retry {
            message,
            after_ms: None,
        })
    }
}

struct Extension;

impl exports::attricat::host::event_handler::Guest for Extension {
    fn handle_event(event: Event, delivery: Delivery) -> Result<(), Failure> {
        if event.event_type == webhook::RECEIVED_EVENT {
            return webhook::handle_received(&event);
        }
        handler::handle_event(event, delivery)
    }
}

impl exports::attricat::host::webhook_receiver::Guest for Extension {
    fn receive(request: WebhookRequest) -> Result<WebhookOutcome, String> {
        webhook::receive(request)
    }
}

impl exports::attricat::host::command_handler::Guest for Extension {
    fn handle_command(request: CommandRequest) -> Result<CommandResponse, String> {
        match request.handler.as_str() {
            marketplace::FIELD_MAP_COMMAND | marketplace::PREVIEW_COMMAND => {
                marketplace::handle_command(&request.handler, &request.payload)
            }
            _ => handler::handle_command(request),
        }
    }
}

impl exports::attricat::host::deferrable_operations::Guest for Extension {
    fn prepare(request: OperationRequest) -> Result<String, String> {
        match request.operation_id.as_str() {
            documents::OPERATION => documents::prepare(&request),
            marketplace::OPERATION | render_remote::OPERATION => Ok("prepared".into()),
            _ => operation::prepare(request).map_err(operation::diagnostic),
        }
    }

    fn start(_request: OperationRequest) -> Result<String, String> {
        Ok("started".into())
    }

    fn process_batch(request: OperationRequest) -> Result<BatchOutcome, Failure> {
        match request.operation_id.as_str() {
            documents::OPERATION => documents::process_batch(&request),
            marketplace::OPERATION => marketplace::process_batch(&request),
            render_remote::OPERATION => render_remote::process_batch(&request),
            _ => operation::process_batch(request),
        }
    }

    fn checkpoint(_request: OperationRequest) -> Result<(), String> {
        Ok(())
    }

    fn finish(_request: OperationRequest) -> Result<(), String> {
        Ok(())
    }

    fn cancel(_request: OperationRequest) -> Result<(), String> {
        Ok(())
    }
}

export!(Extension);
