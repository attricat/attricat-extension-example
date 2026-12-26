// End-to-end check of the marketplace exports (Shopify, Amazon, Allegro)
// against a running Attricat development server and the local marketplace
// mock. It creates host-managed connections (client credentials, a refresh
// token, the device-code grant and a browser-authorized authorization code),
// publishes listings with variants and an image, runs connector jobs and
// checks what the mock received.
//
// Prerequisites (see README "Marketplace exports"): the current release is
// side-loaded with every capability and host permission granted and enabled,
// the API runs with the EXTENSION_DEV_EGRESS_*, EXTENSION_PUBLIC_FILE_BASE_URL
// and EXTENSION_OAUTH_* settings, and the mock runs (`just mock-marketplace`).
// Then:
//
//   ATTRICAT_WEB_URL=http://127.0.0.1:5173 ATTRICAT_SESSION_FILE=.acli-session \
//     [API_LOG=<api log file>] just e2e-marketplace
//
// With API_LOG it also checks that no credential reached the API log.

import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';

const extensionId = 'attricat-extension-example';
const WEB = (process.env.ATTRICAT_WEB_URL ?? '').replace(/\/$/, '');
const SESSION_FILE = process.env.ATTRICAT_SESSION_FILE;
if (!WEB || !SESSION_FILE) {
  console.error('Set ATTRICAT_WEB_URL and ATTRICAT_SESSION_FILE (an acli --session-file).');
  process.exit(2);
}
const session = JSON.parse(readFileSync(SESSION_FILE, 'utf8'));
const mockUrl = process.env.MOCK_INSPECT_URL ?? 'http://127.0.0.1:9080';
const suffix = Date.now().toString(36);
const step = (message) => console.log(`\n▸ ${message}`);
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

// ---- HTTP helpers -------------------------------------------------------------

const cookies = { attricat_session: session.session, attricat_csrf: session.csrf };
const cookieHeader = () => Object.entries(cookies).map(([name, value]) => `${name}=${value}`).join('; ');
const api = async (method, path, body, { expect = [200, 201, 202, 204], raw } = {}) => {
  const headers = {
    cookie: cookieHeader(),
  };
  if (cookies.attricat_csrf) headers['x-attricat-csrf'] = cookies.attricat_csrf;
  let payload;
  if (raw) {
    payload = raw.body;
    // FormData sets its own multipart boundary.
    if (raw.contentType) headers['content-type'] = raw.contentType;
  } else if (body !== undefined) {
    payload = JSON.stringify(body);
    headers['content-type'] = 'application/json';
  }
  const response = await fetch(`${WEB}/api${path}`, { method, headers, body: payload });
  for (const cookie of response.headers.getSetCookie()) {
    const [pair] = cookie.split(';');
    const [name, value] = pair.split('=');
    cookies[name] = value;
  }
  const text = await response.text();
  const parsed = text ? (() => { try { return JSON.parse(text); } catch { return text; } })() : null;
  if (!expect.includes(response.status)) {
    throw new Error(`${method} ${path} -> ${response.status}: ${text.slice(0, 500)}`);
  }
  return parsed;
};
const mock = async (path, body) => {
  const response = await fetch(`${mockUrl}${path}`, {
    method: body === undefined ? 'GET' : 'POST',
    headers: { 'content-type': 'application/json' },
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  return response.json();
};

const waitFor = async (label, check, timeoutMs = 120_000) => {
  const started = Date.now();
  for (;;) {
    const result = await check();
    if (result) return result;
    if (Date.now() - started > timeoutMs) throw new Error(`timed out waiting for ${label}`);
    await sleep(500);
  }
};

const runJobs = async (jobs, key) => {
  const runIds = [];
  for (const job of jobs) {
    const result = await api('POST', `/blueprint-connector-jobs/${job.id}/run`, { idempotency_key: `${key}-${job.code}`.slice(0, 40) });
    runIds.push(...result.run_ids.map((id) => ({ id, job: job.code })));
  }
  return waitRuns(runIds);
};

const waitRuns = async (runIds) => {
  const runs = [];
  for (const { id, job } of runIds) {
    const run = await waitFor(`run ${job}`, async () => {
      const current = await api('GET', `/extension-operation-runs/${id}`);
      return ['completed', 'dead_letter', 'cancelled'].includes(current.status) ? current : undefined;
    });
    runs.push({ ...run, job });
    console.log(`  ${job}: ${run.status} ${JSON.stringify(run.progress?.stats ?? run.progress)}`);
  }
  return runs;
};

const exportStatus = (recordId) => api('GET', `/records/${recordId}/export-status`);
const statusAt = async (recordId, connection) =>
  (await exportStatus(recordId)).statuses.find((mapping) => mapping.connection === connection);

// ---- scenario -------------------------------------------------------------------

step('reset the mock and check the installation');
await mock('/reset', {});
const extension = await api('GET', `/extensions/${extensionId}`);
assert.equal(extension.installation.state, 'enabled', 'side-load, grant and enable the current release first');
// Connections and channels of earlier runs would collide or run again.
for (const existing of (await api('GET', `/extensions/${extensionId}/connections`)).items) {
  await api('DELETE', `/extensions/${extensionId}/connections/${existing.connection}`);
}

step('create host-managed connections');
const connection = (input) => api('POST', `/extensions/${extensionId}/connections`, input);
const shopify = await connection({
  connection: 'shopify-eu', kind: 'shopify', display_name: 'Shopify EU', grant_type: 'client_credentials',
  token_url: 'https://shop.mock.test/admin/oauth/access_token', client_id: 'shopify-client', client_secret: 'shopify-secret',
  parameters: { api_base: 'https://shop.mock.test', api_version: '2026-10' },
});
assert.equal(shopify.status, 'active');
for (const name of ['amazon-de', 'amazon-feed']) {
  await connection({
    connection: name, kind: 'amazon', display_name: name, grant_type: 'refresh_token',
    token_url: 'https://lwa.mock.test/auth/o2/token', client_id: 'amzn-client', client_secret: 'amzn-secret',
    refresh_token: 'Atzr|initial-refresh-token',
    parameters: { seller_id: 'A1SELLER', marketplace_id: 'A1PA6795UKMFR9', currency: 'EUR' },
  });
}
const allegro = await connection({
  connection: 'allegro-pl', kind: 'allegro', display_name: 'Allegro PL', grant_type: 'device_code',
  token_url: 'https://allegro.mock.test/auth/oauth/token', device_authorization_url: 'https://allegro.mock.test/auth/oauth/device',
  client_id: 'allegro-client', client_secret: 'allegro-secret', parameters: { currency: 'PLN' },
});
assert.equal(allegro.status, 'pending_authorization');
const device = await api('POST', `/extensions/${extensionId}/connections/allegro-pl/device-authorization`);
console.log(`  Allegro asks the operator to enter ${device.device_user_code} at ${device.device_verification_uri}`);
assert.equal((await api('POST', `/extensions/${extensionId}/connections/allegro-pl/device-authorization/poll`)).status, 'pending_authorization');
await mock('/allegro/approve', { user_code: device.device_user_code });
// The host polls the token endpoint no faster than the device interval (5 s).
await waitFor('Allegro device authorization', async () => {
  const polled = await api('POST', `/extensions/${extensionId}/connections/allegro-pl/device-authorization/poll`);
  return polled.status === 'active' ? polled : undefined;
}, 30_000);

step('authorize an Allegro account in the browser');
const webAllegro = await connection({
  connection: 'allegro-web', kind: 'allegro', display_name: 'Allegro (browser)', grant_type: 'authorization_code',
  token_url: 'https://allegro.mock.test/auth/oauth/token', authorization_url: 'https://allegro.mock.test/auth/oauth/authorize',
  client_id: 'allegro-client', client_secret: 'allegro-secret', parameters: { currency: 'PLN' },
});
assert(webAllegro.redirect_uri, 'set EXTENSION_OAUTH_CALLBACK_URL to the API callback route');
// The browser follows the provider's redirect to the public callback, which
// answers with a redirect back to the management page.
const browserAuthorization = async (approve) => {
  const { authorization_url: authorizationUrl } = await api('POST', `/extensions/${extensionId}/connections/allegro-web/authorization`);
  const { location } = await mock('/allegro/authorize', { authorization_url: authorizationUrl, approve });
  const back = await fetch(location, { redirect: 'manual', headers: { cookie: cookieHeader() } });
  assert.equal(back.status, 303);
  return { location, returnedTo: new URL(back.headers.get('location')) };
};
// Only the browser session that started an authorization can complete it.
const { authorization_url: pendingUrl } = await api('POST', `/extensions/${extensionId}/connections/allegro-web/authorization`);
const { location: pendingReturn } = await mock('/allegro/authorize', { authorization_url: pendingUrl, approve: true });
const signedOut = await fetch(pendingReturn, { redirect: 'manual' });
assert.equal(new URL(signedOut.headers.get('location')).searchParams.get('authorization'), 'signed_out');
const declined = await browserAuthorization(false);
assert.equal(declined.returnedTo.searchParams.get('authorization'), 'failed');
const approved = await browserAuthorization(true);
assert.equal(approved.returnedTo.searchParams.get('authorization'), 'connected');
assert(approved.returnedTo.pathname.endsWith(`/manage/extensions/${extensionId}`));
const replayed = await fetch(approved.location, { redirect: 'manual', headers: { cookie: cookieHeader() } });
assert.equal(new URL(replayed.headers.get('location')).searchParams.get('authorization'), 'expired');
const authorizedWeb = (await api('GET', `/extensions/${extensionId}/connections`)).items.find((item) => item.connection === 'allegro-web');
assert.equal(authorizedWeb.status, 'active');
assert(authorizedWeb.has_refresh_token);
console.log(`  allegro-web: ${authorizedWeb.status}, operator returned to ${approved.returnedTo.pathname}`);

for (const name of ['shopify-eu', 'amazon-de', 'allegro-web']) {
  await api('POST', `/extensions/${extensionId}/connections/${name}/test`);
}
const listed = JSON.stringify(await api('GET', `/extensions/${extensionId}/connections`));
for (const secret of ['shopify-secret', 'amzn-secret', 'allegro-secret', 'Atzr|initial', 'shpat-', 'Atza-', 'allegro-access', 'allegro-refresh']) {
  assert(!listed.includes(secret), `connection listing leaked ${secret}`);
}

step('create a publication channel and listing blueprints with export jobs');
// Jobs run once per enabled channel; switch off channels of earlier runs.
for (const existing of (await api('GET', '/publication-channels')).items) {
  if (existing.enabled && existing.context_code.startsWith('marketplaces_')) {
    await api('PUT', `/publication-channels/${existing.context_id}`, { enabled: false });
  }
}
const contexts = (await api('GET', '/contexts')).items;
const defaultContext = contexts.find((context) => context.code === 'default');
const channel = await api('POST', '/contexts', { code: `marketplaces_${suffix}`, data: {}, parent_id: defaultContext.id });
await api('PUT', `/publication-channels/${channel.id}`, { enabled: true });
const variantCode = `mx_variant_${suffix}`;
const listingCode = `mx_listing_${suffix}`;
const createBlueprint = async (definition) => {
  const created = await api('POST', '/blueprints', { definition });
  await api('POST', `/blueprints/${created.blueprint.id}/versions/${created.blueprint.version}/publish`);
  return created.blueprint;
};
await createBlueprint(`format_version: 1
code: ${variantCode}
name: Marketplace variant ${suffix}
kind: record
views:
  dropdown_option:
    type: dropdown_option
    fields: [sku]
attributes:
  - code: sku
    value_type: string
  - code: size
    value_type: string
  - code: price
    value_type: number
`);
const job = (code, connectionName, input = '{}') => `
  - code: ${code}
    direction: export
    extension_id: ${extensionId}
    operation_id: export
    connection: ${connectionName}
    input: ${input}`;
const listingBlueprint = await createBlueprint(`format_version: 1
code: ${listingCode}
name: Marketplace listing ${suffix}
kind: record
views:
  dropdown_option:
    type: dropdown_option
    fields: [title]
attributes:
  - code: sku
    value_type: string
  - code: title
    value_type: string
  - code: description
    value_type: string
  - code: price
    value_type: number
  - code: image
    value_type: file
    allowed_mime_groups: [image/png]
    allowed_extensions: [png]
    max_bytes: 1048576
  - code: variants
    value_type: relationship
    target_blueprint: ${variantCode}
    cardinality: many
connector_jobs:${job('shopify', 'shopify-eu')}${job('amazon_items', 'amazon-de')}${job('amazon_feed', 'amazon-feed', '{feed: true}')}${job('allegro', 'allegro-pl')}
`);
const jobs = (await api('GET', `/blueprints/${listingBlueprint.id}/connector-jobs`)).items;
assert.equal(jobs.length, 4);

step('create listings with variants and an image, and publish them');
const scalar = (code, value) => ({ kind: 'scalar', attribute_code: code, value });
const record = async (blueprint, values) => (await api('POST', '/records', { blueprint: { code: blueprint }, values })).id;
const publish = (id) => api('POST', `/records/${id}/publications`, { context_id: channel.id });
const small = record.bind(null, variantCode);
const variantS = await small([scalar('sku', `SHIRT-${suffix}-S`), scalar('size', 'S'), scalar('price', 19.99)]);
const variantM = await small([scalar('sku', `SHIRT-${suffix}-M`), scalar('size', 'M'), scalar('price', 21.99)]);
const shirt = await record(listingCode, [
  scalar('sku', `SHIRT-${suffix}`), scalar('title', 'Linen shirt'), scalar('description', 'Breathable linen'), scalar('price', 19.99),
  { kind: 'relationship', attribute_code: 'variants', target_record_id: variantS },
  { kind: 'relationship', attribute_code: 'variants', target_record_id: variantM },
]);
const png = Buffer.from('iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mNk+M9QDwADhgGAWjR9awAAAABJRU5ErkJggg==', 'base64');
const upload = new FormData();
upload.append('file', new Blob([png], { type: 'image/png' }), 'shirt.png');
await api('POST', `/records/${shirt}/file-attributes/image/uploads`, undefined, { raw: { body: upload } });
const mug = await record(listingCode, [scalar('sku', `MUG-${suffix}`), scalar('title', 'Stoneware mug'), scalar('description', 'Dishwasher safe'), scalar('price', 9.5)]);
const broken = await record(listingCode, [scalar('sku', `BROKEN-${suffix}`), scalar('description', 'No title, no price')]);
for (const id of [variantS, variantM, shirt, mug, broken]) {
  await publish(id);
}

step('the export_mapping frame sets the Amazon product type');
const mappingFrame = (await api('GET', '/extensions/runtime')).items.find(
  (item) => item.extension_id === extensionId && item.outlet === 'export_mapping',
);
assert.equal(mappingFrame?.kind, 'panel', 'export_mapping contribution is offered to the host');
const frameSource = await api('GET', `/extensions/${extensionId}/${mappingFrame.id}/artifact`);
assert(/export\s*\{\s*mount\s*\}/.test(String(frameSource)), 'export_mapping artifact is served');
// Unlike other panels, the mapping editor may call the extension's commands.
const fieldMap = (payload) => api('POST', `/extensions/${extensionId}/${mappingFrame.id}/command`,
  { release_id: mappingFrame.release_id, command_id: 'field-map', payload: { export_id: 'amazon', ...payload } });
assert.match((await fieldMap({ product_type: 'not valid' })).error, /capital letters/);
assert.equal((await fieldMap({ product_type: 'SHIRT' })).saved, true);
assert.equal((await fieldMap({})).product_type, 'SHIRT');

step('preview a payload without pushing');
const preview = await api('POST', `/extensions/${extensionId}/exports/amazon/preview`, { record_id: broken, connection: 'amazon-de' });
console.log(`  preview issues: ${preview.issues.join('; ')}`);
assert(preview.issues.includes('title is required'));
assert.equal(preview.payload.productType, 'SHIRT', 'preview uses the mapped product type');

step('run every export job');
const firstRuns = await runJobs(jobs, `first-${suffix}`);
for (const run of firstRuns) assert.equal(run.status, 'completed', `${run.job} did not complete`);
let state = await mock('/state');
const product = Object.values(state.shopify.products).find((item) => item.handle === `shirt-${suffix}`);
assert(product, 'Shopify product exists');
assert.equal(product.variants.length, 2, 'Shopify variants');
assert.equal(product.media[0]?.status, 'READY', 'Shopify media staged and uploaded');
assert(state.amazon.listings[`SHIRT-${suffix}-M`]?.attributes.child_parent_sku_relationship, 'Amazon child listing');
assert.equal(Object.values(state.amazon.feeds)[0]?.status, 'DONE', 'Amazon feed processed');
assert.equal(state.amazon.listings[`SHIRT-${suffix}-M`]?.productType, 'SHIRT', 'Amazon listing uses the mapped product type');
const offer = Object.values(state.allegro.offers).find((item) => item.external?.id === `SHIRT-${suffix}`);
assert.equal(offer?.publication.status, 'ACTIVE', 'Allegro offer active after polling');
await waitFor('marketplaces to fetch the public image link', async () => {
  const current = await mock('/state');
  return current.amazon.listings[`SHIRT-${suffix}`]?.image?.status === 200 ? current : undefined;
}, 15_000);
for (const name of ['shopify-eu', 'amazon-de', 'amazon-feed', 'allegro-pl']) {
  assert.equal((await statusAt(shirt, name))?.status, 'synced', `shirt at ${name}`);
  const rejected = await statusAt(broken, name);
  assert.equal(rejected?.status, 'rejected', `broken listing at ${name}`);
  console.log(`  broken at ${name}: ${rejected.error.code} ${rejected.error.message}`);
}
assert.equal((await api('GET', `/extensions/${extensionId}`)).installation.state, 'enabled');

step('throttling and a temporary 5xx defer or retry without quarantine');
await mock('/fail', { host: 'shop.mock.test', path: '/admin/api', status: 429, retryAfter: 1 });
await mock('/fail', { host: 'allegro.mock.test', path: '/sale/product-offers', status: 503, retryAfter: 1 });
await api('POST', `/records/${mug}/values`, { values: [scalar('price', 11.25)] }, { expect: [200, 201] });
await publish(mug);
const throttledRuns = await runJobs(jobs.filter((item) => ['shopify', 'allegro'].includes(item.code)), `throttle-${suffix}`);
for (const run of throttledRuns) assert.equal(run.status, 'completed', `${run.job} after a throttle/5xx`);
state = await mock('/state');
assert.equal(Object.values(state.shopify.products).find((item) => item.handle === `mug-${suffix}`)?.variants[0].price, '11.25');
assert.equal((await api('GET', `/extensions/${extensionId}`)).installation.state, 'enabled');

step('an uncertain push is reconciled by SKU before pushing again');
await mock('/fail', { host: 'sellingpartnerapi.mock.test', path: `/listings/2021-08-01/items/A1SELLER/MUG-${suffix}`, mode: 'hang', delayMs: 6000 });
await api('POST', `/records/${mug}/values`, { values: [scalar('description', 'Dishwasher and microwave safe')] }, { expect: [200, 201] });
await publish(mug);
const amazonItems = jobs.filter((item) => item.code === 'amazon_items');
await runJobs(amazonItems, `uncertain-${suffix}`);
assert.equal((await statusAt(mug, 'amazon-de'))?.status, 'uncertain');
await api('POST', `/extensions/${extensionId}/export-status/retry`, { connection: 'amazon-de', record_ids: [mug], run: true }, { expect: [202] })
  .then((result) => waitRuns(result.run_ids.map((id) => ({ id, job: 'amazon_items retry' }))));
assert.equal((await statusAt(mug, 'amazon-de'))?.status, 'synced');

step('a fixed record is retried on its own');
await api('POST', `/records/${broken}/values`, { values: [scalar('title', 'Fixed listing'), scalar('price', 5)] }, { expect: [200, 201] });
await publish(broken);
const retried = await api('POST', `/extensions/${extensionId}/export-status/retry`, { connection: 'shopify-eu', record_ids: [broken], run: true }, { expect: [202] });
await waitRuns(retried.run_ids.map((id) => ({ id, job: 'shopify retry' })));
assert.equal((await statusAt(broken, 'shopify-eu'))?.status, 'synced');

step('an edit that only withdraws approval keeps the approved version live');
for (const id of [mug, shirt]) {
  await api('POST', `/records/${id}/values`, { values: [scalar('title', 'Not approved yet')] }, { expect: [200, 201] });
}
const editedRuns = await runJobs(jobs, `edited-${suffix}`);
for (const run of editedRuns) assert.equal(run.status, 'completed');
state = await mock('/state');
for (const handle of [`mug-${suffix}`, `shirt-${suffix}`]) {
  const live = Object.values(state.shopify.products).find((item) => item.handle === handle);
  assert(live, `${handle} stays live`);
  assert(!JSON.stringify(live).includes('Not approved yet'), `${handle} keeps its approved version`);
}
assert(state.amazon.listings[`MUG-${suffix}`], 'Amazon listing stays live');
for (const name of ['shopify-eu', 'amazon-de', 'allegro-pl']) {
  assert.equal((await statusAt(mug, name))?.status, 'synced', `edited mug at ${name}`);
}

step('unpublishing takes down a version kept live after an edit, on every destination');
await api('POST', `/records/${mug}/publications/unpublish`, { context_id: channel.id });
const withdrawRuns = await runJobs(jobs, `withdraw-${suffix}`);
for (const run of withdrawRuns) assert.equal(run.status, 'completed');
state = await mock('/state');
assert(!Object.values(state.shopify.products).some((item) => item.handle === `mug-${suffix}`), 'Shopify product deleted');
assert(!state.amazon.listings[`MUG-${suffix}`], 'Amazon listing deleted');
const mugOffers = Object.values(state.allegro.offers).filter((item) => item.external?.id === `MUG-${suffix}`);
assert.equal(mugOffers.length, 1, 'an update changes the mapped offer instead of creating another');
assert.equal(mugOffers[0].publication.status, 'ENDED');
for (const name of ['shopify-eu', 'amazon-de', 'allegro-pl']) {
  assert.equal((await statusAt(mug, name))?.status, 'withdrawn', `mug at ${name}`);
}

step('deleting a record whose approval an edit withdrew takes it down');
await api('DELETE', `/records/${shirt}`);
const deleteRuns = await runJobs(jobs, `delete-${suffix}`);
for (const run of deleteRuns) assert.equal(run.status, 'completed');
state = await mock('/state');
assert(!Object.values(state.shopify.products).some((item) => item.handle === `shirt-${suffix}`), 'deleted Shopify product removed');
assert(!state.amazon.listings[`SHIRT-${suffix}`], 'deleted Amazon listing removed');

step('a second run pushes nothing that did not change');
const quietRuns = await runJobs(jobs.filter((item) => item.code === 'shopify'), `quiet-${suffix}`);
assert.equal(quietRuns[0].progress.stats.synced ?? 0, 0);

step('export health and secrets');
const health = await api('GET', '/export-status');
console.log(`  ${health.counts.filter((count) => count.extension_id === extensionId).map((count) => `${count.connection}:${count.status}=${count.count}`).join(' ')}`);
assert.equal((await mock('/secrets-check')).leaked.length, 0);
assert.equal((await mock('/state')).leaks.length, 0, 'no refresh token was used twice');
const log = process.env.API_LOG ? readFileSync(process.env.API_LOG, 'utf8') : '';
for (const secret of ['shopify-secret', 'amzn-secret', 'allegro-secret', 'Atzr|initial', 'shpat-', 'Atza-', 'allegro-access-', 'allegro-refresh-']) {
  assert(!log.includes(secret), `API log contains ${secret}`);
}
console.log('\n✓ marketplace export end-to-end check passed');
