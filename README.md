# attricat-extension-example

`attricat-extension-example` is the reference Attricat extension. It implements
three features end to end, **context-aware computed numeric attributes**,
**PDF document generation** for a record or an Explorer selection, and
**marketplace exports** of published listings to Shopify, Amazon and Allegro
(local mocks of their APIs), and uses them to show nearly every part of the
extension system in a single release on the **`attricat:host@1.2.0`** ABI.

```yaml
extensions:
  attricat-extension-example:
    formulas:
      price_gross: price_net * (1 + vat_rate)
```

When `price_net` or `vat_rate` changes in a context, `price_gross` is
recalculated and written **in that same context**.

## What it demonstrates

| Surface | How the extension uses it | Code |
| --- | --- | --- |
| One component, 1.2 world | One `server.wasm` exports `event-handler`, `command-handler`, `deferrable-operations` and `webhook-receiver` (`webhook-extension`) | `server/component/src/lib.rs` |
| `server.webhooks` + `secrets.read` | **External values**: an external system pushes `{record_id, context_id, attribute_code, value}`. `receive` checks a timestamped HMAC-SHA256 signature with an extension secret, answers `GET ?challenge=` handshakes and keeps the body with the sender's delivery ID as dedupe key; the `webhook.received.v1` handler reads the payload back and writes the value | `webhook.rs` |
| `server.event_handlers` | `record.updated.v1` (a save) and `attribute_value.changed.v1` (values written on their own) recalculate formulas whose inputs changed, completing chains in dependency order, and skips the events its own writes cause by the delivery's `source-name` | `handler.rs` |
| Typed outcomes | Invalid formulas and payloads are `rejected` (recorded, never retried); host call failures `retry` with backoff instead of quarantining | `handler.rs`, `operation.rs`, `documents/` |
| `clock` | Activity entries carry the host's wall-clock time | `activity.rs` |
| `server.commands` | describe, preview, recalculate, attribute settings, activity | `handler.rs` |
| Interactive `server.operations` | `recalculate-selection` reads the frozen selection, writes through `attricat-data.batch`, annotates records, streams a CSV report | `operation.rs` |
| Streamed output artifacts | `generate-documents` renders separate PDFs, a stored ZIP or one combined PDF across checkpointed batches, plus a `report.json` | `documents/` |
| `scoped_configuration` | Per-attribute rounding and unit for each blueprint revision | `host.rs`, `attribute-settings.js` |
| `storage.extension` | A per-revision formula index and an activity log, written by the server and read by clients | `activity.rs`, `client/lib.js` |
| `event_contracts` + `events.emit` | Publishes `plugin.attricat-extension-example.formula_recalculated.v1` | `handler.rs` |
| `attricat.annotations.write` | Tags checked records `formulas-checked`, and documented records `document-generated` with `last_document` metadata, from runs; the event handler records `last_recalculated` metadata with an annotation-only `attricat.command.v1` batch | `operation.rs`, `documents/`, `handler.rs`, `host.rs` |
| `logging.write` | Operation failures are logged; the host redacts persisted diagnostics | `operation.rs` |
| `route` + `navigation` | **Formula workbench** app: feature tour, activity, your runs, syntax | `client/app.jsx` |
| `route` + `navigation` | **Document templates**: a list page and one page per template (in-frame screens; the host URL stays fixed) with its editor, where `{{ attribute_code }}` marks are replaced with saved values; versioned saves through commands | `client/templates.jsx`, `documents/templates.rs` |
| `record_tab` | A **Formulas** tab on product records: formulas evaluated in the selected context, ad-hoc preview, recalculation | `client/inspector.js` |
| `record_field_notes` | One command describes a record's fields: a **Computed** badge (whose action opens the recalculation dialog) and the formula on each target, **Feeds …** on each input, and the last generated document beneath each file; the host renders them | `handler.rs` (`describe-fields`) |
| `form_assist` at `record_form` | **Formula preview**: while a record is entered (in the record form or a new table row), changing `price_net` or `vat_rate` proposes `price_gross` and `price_deposit` from the revision's formulas, with the formula as the field's note; targets the person edited are kept and feed later formulas. A blueprint runs it by listing `attricat-extension-example/formula-preview` in `views.detail.extensions` | `form_assist.rs` (`propose-formulas`) |
| `record_action` (action) | **Recalculate formulas** calls a command whose notification and `refresh` the host applies; **Generate document…** opens the documents dialog | `manifest.json`, `handler.rs` |
| `explorer_row_action` / `explorer_bulk_action` (action) | **Recalculate formulas…** and **Generate documents…** open the matching dialog for the row or selection | `manifest.json` |
| `action_dialog` | Two dialogs, one per task: recalculate formulas or generate documents; each starts, follows and cancels runs and downloads outputs; the host renders the title and close control | `client/*-dialog.js`, `client/dialog-*.js` |
| `explorer_table_cell` (`cell`) | `computed-number`: a declarative cell the host draws for number and integer table columns, with optional `precision` (0–6 decimal places) and `unit` props; no frame or extension code runs per cell | `manifest.json` |
| `blueprint_attribute_configuration` | Rounding/unit editor in the blueprint editor | `client/attribute-settings.js` |
| `blueprint_detail_panel` (panel) | The revision's validated formulas | `client/blueprint-panel.js` |
| `data_health_card` (panel) | Evaluation, write, error and run counters | `client/health-card.js` |
| `record_header_action` (action) | **Check formulas**: a command that validates the record's revision and reports its formulas | `manifest.json`, `handler.rs` |
| `agent.actions` (optional) | The workspace agent can run **Recalculate formulas**, **Check formulas** and **Recalculate formulas now** for a user who approves each run; dialog actions stay the app's | `manifest.json` |
| `explorer_action` (action) | **Show formulas**: a command listing the displayed revision's formulas | `manifest.json`, `handler.rs` |
| `blueprint_panel` (panel) | Formula dependency summary, marking chained formulas | `client/blueprint-summary.js` |
| `blueprint_publish_check` (panel) | Informational: the formulas to expect and when they are validated | `client/publish-check.js` |
| `audit_event_panel` (panel) | The extension's recent activity beside an audit event | `client/audit-panel.js` |
| `server.exports` + `server.connections` | **Marketplace exports**: an `export` connector job pushes connector page v2 rows (with expanded variants) to Shopify Admin GraphQL, Amazon SP-API listings or a JSON listings feed, and Allegro offer commands, and closes out withdrawn records; per-record status lives in the host's mapping store (`mappings.begin/commit/release`), throttling defers with `resume-after-ms`, and an uncertain push is reconciled by SKU | `marketplace/` |
| `network.request` + `host_permissions` | Brokered HTTPS with per-rule request budgets; host-managed connections (client credentials, refresh token, device code, browser authorization code) inject the tokens, so the component never sees a credential | `marketplace/mod.rs` |
| `attricat.files.read` / `public_links`, `artifacts.read` | Shopify staged media uploads stream a record file; Amazon and Allegro fetch an expiring public link; the Amazon feed document is delivered and its report fetched back | `marketplace/shopify.rs`, `marketplace/amazon.rs` |
| `export_mapping` (panel) | **Product type** per destination on the management page; the one panel allowed to call commands (`field-map`) | `client/export-mapping.js` |
| `preview_command` | `preview-listing` shows the payload a push would send and the destination's checks, without pushing | `marketplace/mod.rs` |
| Client runtime | `command`, `request`, `storage`, `refresh`, `notify`, `navigate`, `operations.*`, `dialog.*`, context and theme events | `client/*` |

Record and Explorer contributions declare the blueprint view they belong to
and appear only on blueprints whose view lists them, in the listed order. To
show everything on a formula blueprint:

```yaml
views:
  detail:
    type: stack
    extensions:
      - attricat-extension-example/recalculate-record
      - attricat-extension-example/generate-record-document
      - attricat-extension-example/check-formulas
      - attricat-extension-example/open-workbench
      - attricat-extension-example/formula-inspector
      - attricat-extension-example/formula-preview
  table:
    type: table
    extensions:
      - attricat-extension-example/show-formulas
      - attricat-extension-example/recalculate-row
      - attricat-extension-example/generate-row-document
      - attricat-extension-example/recalculate-selection-action
      - attricat-extension-example/generate-selection-documents
      - attricat-extension-example/recalculate-selection-now
```

The field-note **Computed** badge, the table cell, the attribute editor and the
panels need no entry.

The marketplace exports run as connector jobs that a listing blueprint
declares (see [Marketplace exports](#marketplace-exports)); they need no view
entry. The release does not use the client capabilities that have no
`attricat.*` method yet.

## How it works

### Formulas

Formulas are immutable blueprint metadata in the namespaced table above: the
key is a numeric target attribute code, the value its expression. Expressions
use numeric literals, numeric attribute codes, `+ - * /`, unary minus and
parentheses (`server/formula-core`). The server rejects unknown, non-numeric,
self-referencing and cyclic formulas.

Values are always read already resolved by the host, so context fallback keeps
Attricat's semantics; the extension never resolves contexts itself. A target is
written only when its direct value in that context differs from the result.
Comparison uses a relative tolerance, because Attricat stores decimals
(`99.99 * 1.23` computes as `122.98769999999999` and reads back as `122.9877`).
Writes carry the extension's provenance (`extension:attricat-extension-example`).

### One component, four exports

`server.wasm` targets the `webhook-extension` world of `attricat:host@1.2.0`
(`server/component/wit`). An extension contributes at
most once to each UI outlet and has one action dialog, so both interactive
operations share the record, row and bulk actions and the dialog, which
dispatches by task; the `operations` export dispatches by operation ID, which
also routes the `export` connector job to `marketplace/`.

- **`event-handler`** and **`command-handler`**: the event handler and client
  commands use the typed `api` imports (`read`, `write`, scoped configuration)
  and `call` for storage, events and logging.
- **`deferrable-operations`**: the interactive runs read only their frozen selection
  (values already resolved in the run's context) and write only through
  `attricat-data.batch`. Direct `api` catalog access is refused inside a run.
- **`webhook-receiver`**: runs while the sender waits and can only read
  configuration, secrets and storage, so it only authenticates and keeps the
  request. The `apply-external-values` event handler does the write later,
  with the host's retries.

### External values webhook

Set the extension's signing secret, then create an endpoint. The manifest
declares `example-webhook-secret` as required in `server.secrets`, so the
extension's **Secrets** tab lists it; to use another name, set the
`webhook_secret` configuration field and add a secret by that name. Secrets
belong to this extension and need Attricat 1.12 or later:

```sh
printf %s "$SECRET" | acli extension secret set attricat-extension-example example-webhook-secret --value-stdin
acli extension webhook create attricat-extension-example --webhook external-values --endpoint erp
```

The response's `url` (or `path`) is shown once. Sign each request with
`x-example-signature: t=<unix seconds>,v1=<hex HMAC-SHA256 of "<t>.<body>">`;
signatures older than five minutes are refused, and `x-example-delivery`
deduplicates retries:

```sh
body='{"record_id":"…","context_id":"…","attribute_code":"price_net","value":12.5}'
t=$(date +%s); sig=$(printf %s "$t.$body" | openssl dgst -sha256 -hmac "$SECRET" -hex | cut -d' ' -f2)
curl -X POST "$URL" -H "x-example-signature: t=$t,v1=$sig" -H "x-example-delivery: 1" -d "$body"
```

The written value shows up in the activity log with source `webhook`. Its
`attribute_value.changed.v1` carries this extension's own source, so the formula
handler does not recalculate from it.

A per-formula problem (a non-numeric value) is recorded in the activity log
and the delivery succeeds. Invalid formulas are recorded too and the delivery
is `rejected`, which the host records without retrying. Host failures are
returned as `retry`, so the host retries the delivery or batch with backoff;
only a `fault` (never returned here), a trap or a timeout quarantines the
installation.

Formulas are indexed in dependency order. The handler treats each target it
writes as a changed input for the formulas after it, and the interactive run
feeds each result into the values it evaluates next, so a chain such as
`price_deposit = "price_gross * 0.2"` completes in one delivery or batch. That
is what lets the handler skip the events its own writes cause.

### Documents

`generate-documents` (`server/component/src/documents/`) takes a template ID
and version and an output mode (separate PDFs, a stored ZIP archive, or one
combined PDF). Templates are managed on the **Document templates** route and
stored under the `document-templates` storage key; until the first save the
built-in `summary` and `label` apply (built-ins can be edited, not deleted).

A template is text: a one-line title and a body. Each `{{ attribute_code }}`
mark is replaced with the record's saved value in the run's context (with
context fallback), and a mark without a value prints as `-`. Three marks name
the record itself: `{{ record.id }}`, `{{ record.fingerprint }}` (the first 16
hex digits of the captured content's SHA-256) and `{{ record.values }}` (every
saved value, one `code: value` line each, body only). An empty title falls
back to the record ID. The route embeds an editor per template that checks
marks as you type, inserts them at the caret and previews the text with marks
highlighted; `save-template` validates them again. The list and each template's page are screens of the frame's in-memory router, because the host keeps a route's URL fixed and gives extensions no subpaths.

Every save bumps the template's version. The dialog starts a run of the
version it shows; the run rejects a version that changed meanwhile and
snapshots the template in its checkpoint, so later edits never change a
started or retried run. The run captures only the values the template's marks
name, and `report.json` lists each record's `missing_values`.

The server component reads the run's frozen selection one record per batch,
captures each record's rendering input once (with a SHA-256 fingerprint),
renders a PDF from that capture, and checkpoints every step so a retried batch
appends identical bytes. Successfully finalized records receive the
`attricat-extension-example:document-generated` tag and `last_document`
metadata in the extension's own namespace; combined outputs annotate only
after the archive or PDF is finalized. Every run also produces a
`report.json` with per-record results, including annotation failures.

Intentional failure: a template that names values fails a record that has
none of them saved. These records are reported as failed in the run outcome and report;
the run itself still completes.

### Marketplace exports

`server/component/src/marketplace/` is a test exporter for the export platform
of `attricat:host` 1.1: it shows how an exporter uses connections, brokered
requests, the mapping store and connector jobs, and it targets the local
stand-ins in `e2e/marketplace/mock-server.mjs`, never the real services. It is
not a production integration.

A listing blueprint runs it through connector jobs. Each job names a
host-managed connection of kind `shopify`, `amazon` or `allegro`; `input:
{feed: true}` sends Amazon listings as one JSON feed instead of item by item:

```yaml
connector_jobs:
  - code: shopify
    direction: export
    extension_id: attricat-extension-example
    operation_id: export
    connection: shopify-eu
    input: {}
```

The exporter reads `sku`, `title`, `description`, `price`, an `image` file and
`variants` (a relationship to records with `sku`, `size` and `price`). Rows
come from the job's publication channel; unpublishing or deleting a record
withdraws it. An edit only withdraws the record's approval, so the listing keeps
its last approved version until the record is published again. To take such a
listing down, unpublish or delete the record.

### Shared state in extension storage

| Key | Writer | Readers |
| --- | --- | --- |
| `formulas:<blueprint_id>:<version>` | handler and commands, whenever they read a record of the revision | field notes, blueprint panel, attribute settings, dialog, interactive run |
| `activity` | handler, commands, interactive run (optimistic concurrency with retries) | workbench, health card |
| `templates` | `save-template` / `delete-template` commands (optimistic concurrency per template version) | templates route and dialog (`list-templates`), document runs |
| `field-map:<export_id>` | `field-map` command from the `export_mapping` panel | export runs and `preview-listing` |
| `feed:<run_id>:<record_id>`, `withdrawn-cursor:<connection>:<job>:<channel>` | export runs | export runs |

The index lets read-only panels (which cannot call commands) and interactive
runs (which cannot read blueprints) work with validated formulas without
parsing YAML themselves. A revision is indexed the first time one of its
records is updated or inspected.

### Client contributions

Every artifact is a self-contained ES module bundled by
`scripts/build-client.mjs`, one per manifest artifact. Attricat mounts each in
its own `sandbox="allow-scripts"` iframe with an opaque origin and no network.
That has practical consequences that the code follows:

- **Forms never submit.** There is no `allow-forms`, so the `submit` event
  never fires; use button and key handlers.
- **Renders are context-driven.** Re-render on `attricat:context-changed.v1`
  only when the context actually changed, so a pending save or preview isn't
  discarded.
- **Theme follows the host.** Read `attricat.theme` and restyle on
  `attricat:theme-changed.v1`; frames stay mounted.

## Build, test, and package

```sh
rustup target add wasm32-unknown-unknown
cargo install wasm-tools --locked
pnpm install

just check   # fmt + Rust unit tests (formula core, server, PDF and ZIP writers)
just pack    # dist/attricat-extension-example-<version>.tar.zst
```

`just pack` builds the client bundles and the component, fails if
`server.wasm` imports anything other than `attricat:host@1.2.0`, and packages
exactly the files the manifest declares. The release profile optimizes for
size because the host compiles the component on first use.

## Test against the running development server

Unit tests are not sufficient; verify against a running Attricat as described
in [AGENTS.md](AGENTS.md):

1. Side-load the archive (**Manage → Extensions → Upload archive**, or
   `acli extension sideload`). Remove the previous installation first if the
   host refuses a duplicate; removal also clears scoped configuration.
2. Grant every capability in `manifest.json` and the event publish grant:
   `acli extension grant --grant-kind event_publish --grant-id formula-recalculated attricat-extension-example`.
3. Enable the extension, then run the browser + API suite:

   ```sh
   acli --session-file .acli-session auth login default.local --email "$EMAIL" --password-stdin
   ATTRICAT_WEB_URL=http://127.0.0.1:<web-port> ATTRICAT_SESSION_FILE=.acli-session just e2e
   ```

`e2e/verify.mjs` creates its own context, blueprint revision (with a chained
formula table, a file attribute and two `computed-number` columns), records and a
datasheet upload, then checks the formula, document and webhook features and
their UI contributions in Chromium. File panels appear only beneath read-only
file values, so that check signs in as the server's sample viewer.

### Marketplace exports against the mock

Grant the release's host permissions too (`acli extension grant --grant-kind
host_permission --grant-id <id>` for each `host_permissions` ID). The API must
reach the mock instead of the internet, which Attricat allows only in
development (`ATTRICAT_DEVTOOLS=true`). Add to Attricat's `.env` and restart
the API:

```sh
EXTENSION_DEV_EGRESS_RESOLVE=*.mock.test=127.0.0.1:9443
EXTENSION_DEV_EGRESS_CA_FILE=/absolute/path/to/attricat-extension-example/e2e/marketplace/tls/ca.pem
EXTENSION_PUBLIC_FILE_BASE_URL=http://127.0.0.1:<api-port>/api/public/extension-files/
EXTENSION_OAUTH_CALLBACK_URL=http://127.0.0.1:<api-port>/api/public/extension-oauth/callback
EXTENSION_OAUTH_RETURN_URL=http://127.0.0.1:<web-port>/manage/extensions/
```

Then start the mock and run the scenario:

```sh
just mock-marketplace &
ATTRICAT_WEB_URL=http://127.0.0.1:<web-port> ATTRICAT_SESSION_FILE=.acli-session \
  API_LOG=<api log file> just e2e-marketplace
```

`e2e/marketplace/verify.mjs` creates Shopify (client credentials), Amazon
(refresh token) and Allegro (device code, and an authorization code authorized
through the OAuth callback) connections, a publication channel and a listing
blueprint with four export jobs, and publishes listings with variants and an
image. It checks variants, staged image uploads, single-item and feed listings
polled to completion, Allegro offer commands polled through deferral,
rejections, the `export_mapping` panel and preview, throttling, a 5xx, an
uncertain push reconciled by SKU, a single-record retry, a listing kept
live after an unapproved edit, withdrawal after unpublishing and deleting, and that no credential reaches the mock's query strings or, with
`API_LOG`, the API log. The mock's inspection API at `http://127.0.0.1:9080`
shows what it received (`/state`, `/requests`) and injects failures (`/fail`).
`e2e/marketplace/tls/` is a test CA and certificate for `*.mock.test`, copied
from Attricat's `apps/api/tests/fixtures/mock-tls`; never trust it outside
development.

## License

MIT. See [LICENSE](LICENSE).
