/* extension_configuration, drawn natively: the installation configuration as
 * a form on the management page's Configuration tab. The host keeps the JSON
 * editor beside it and saves; this form proposes the whole configuration.
 * It is shown before the extension is enabled, so it has no grants and makes
 * no host calls. */
import { useConfigurationEditor, useLocale } from '@attricat/extension';
import { Stack, Text, TextField } from '@attricat/ui-kit';

type Configuration = { webhook_secret?: string };

/* The secret the manifest declares, used while the field is empty. */
const defaultSecret = 'example-webhook-secret';
/* The configuration schema's limit. */
const maximumSecretName = 128;

export const ExtensionSettings = () => {
  const editor = useConfigurationEditor<Configuration>();
  const polish = useLocale().startsWith('pl');
  const configuration = editor.configuration;
  return (
    <Stack gap="sm">
      <Text tone="muted" size="sm">
        {polish
          ? 'Webhook wartości zewnętrznych sprawdza podpis kluczem z sekretów tego rozszerzenia.'
          : 'The external values webhook checks signatures with a key from this extension’s secrets.'}
      </Text>
      <TextField
        disabled={editor.readOnly}
        error={editor.errors[0]}
        helperText={
          polish
            ? `Nazwa sekretu z kluczem podpisu. Pozostaw puste, aby użyć ${defaultSecret}.`
            : `The name of the secret holding the signing key. Leave it empty to use ${defaultSecret}.`
        }
        label={polish ? 'Sekret podpisu webhooka' : 'Webhook signing secret'}
        maxLength={maximumSecretName}
        onChange={({ value }) => {
          // Settings this form doesn't show, added as JSON, are kept.
          const { webhook_secret: _previous, ...rest } = configuration;
          const name = value.trim();
          void editor.propose(name ? { ...rest, webhook_secret: name } : rest);
        }}
        placeholder={defaultSecret}
        value={configuration.webhook_secret ?? ''}
      />
    </Stack>
  );
};
