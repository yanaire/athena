// Reuse the native desktop fixture for the visual capture matrix.
process.env.ATHENA_NATIVE_BROWSER_EVIDENCE ??= process.env.ATHENA_VISUAL_EVIDENCE ?? 'qa/browser-evidence/surfaces';
await import('./native-desktop-browser-test.mjs');
