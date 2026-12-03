// Syntax themes for Expressive Code in the artifact palette: gold keywords and
// tags, blue names and types, green strings, orange numbers and variables,
// muted italic comments. Code block chrome comes from Starlight's CSS
// variables (`useStarlightUiThemeColors`), so only the token colors live here.

function artifactTheme({ name, type, ink, muted, accent, blue, green, amber, red }) {
  const rule = (scope, foreground, fontStyle) => ({
    scope,
    settings: fontStyle ? { foreground, fontStyle } : { foreground },
  });
  return {
    name,
    type,
    colors: { 'editor.foreground': ink },
    tokenColors: [
      rule(['comment', 'punctuation.definition.comment'], muted, 'italic'),
      rule(['keyword', 'storage', 'storage.type', 'storage.modifier', 'entity.name.tag'], accent),
      rule(['keyword.operator', 'punctuation.separator', 'punctuation.terminator'], muted),
      rule(
        [
          'entity.name.function',
          'support.function',
          'entity.name.type',
          'support.type',
          'support.class',
          'entity.other.attribute-name',
          'meta.property-name',
          'support.type.property-name',
        ],
        blue,
      ),
      rule(['string', 'punctuation.definition.string', 'markup.inline.raw'], green),
      rule(
        [
          'constant.numeric',
          'constant.language',
          'constant.other',
          'variable.other.normal',
          'variable.other.special',
          'variable.other.positional',
          'variable.language',
          'variable.parameter',
          'punctuation.definition.variable',
        ],
        amber,
      ),
      rule(['markup.heading', 'markup.bold'], ink, 'bold'),
      rule(['markup.italic'], ink, 'italic'),
      rule(['markup.inserted'], green),
      rule(['markup.deleted', 'invalid'], red),
    ],
  };
}

export const artifactDark = artifactTheme({
  name: 'artifact-dark',
  type: 'dark',
  ink: '#e8e6dc',
  muted: '#a3a197',
  accent: '#e6c06e',
  blue: '#8db6e0',
  green: '#8fcb96',
  amber: '#e8a15a',
  red: '#ef9a8c',
});

export const artifactLight = artifactTheme({
  name: 'artifact-light',
  type: 'light',
  ink: '#1d1d1b',
  muted: '#5f5e58',
  accent: '#8a6400',
  blue: '#2f5d8a',
  green: '#3d7a45',
  amber: '#9a4f0c',
  red: '#9b2c20',
});
