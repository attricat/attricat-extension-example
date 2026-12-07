/* export_mapping (panel): one frame per export destination on the extension's
 * management page. It reads and saves the destination's mapping through the
 * `field-map` server command, which validates it and keeps it in extension
 * storage, where the exporter reads it. Only Amazon uses `product_type`. This
 * is the one panel outlet allowed to call commands. */
import { command, el, mountRenderer } from './lib.js';

export const mount = (root, attricat) =>
  mountRenderer(root, attricat, async ({ export_id: exportId }) => {
    const fieldMap = (payload) => command(attricat, 'field-map', { export_id: exportId, ...payload });
    const current = await fieldMap({});
    const input = el('input', {
      name: 'product_type',
      maxlength: 64,
      placeholder: 'PRODUCT',
      value: current.product_type ?? '',
      'aria-label': `Product type for ${exportId}`,
    });
    const status = el('p', { role: 'status', 'aria-live': 'polite', class: 'muted' });
    // Frames have no allow-forms, so a form would never submit.
    const save = async () => {
      status.className = 'muted';
      status.textContent = 'Saving…';
      try {
        const result = await fieldMap({ product_type: input.value.trim() });
        status.className = result.error ? 'error' : 'ok';
        status.textContent = result.error ?? 'Saved.';
      } catch (error) {
        status.className = 'error';
        status.textContent = `Not saved: ${error.message}`;
      }
    };
    input.addEventListener('keydown', (event) => {
      if (event.key === 'Enter') void save();
    });
    return el('div', { class: 'stack' },
      el('h2', {}, `Product type for ${exportId}`),
      el('p', { class: 'muted' }, 'Listings sent to this destination use this product type; leave it empty for PRODUCT.'),
      el('div', { class: 'row' }, input, el('button', { type: 'button', onclick: save }, 'Save')),
      status,
    );
  }).cleanup;
