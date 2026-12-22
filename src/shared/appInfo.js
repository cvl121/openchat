// The app's public identity: the one place that names the product and the
// GitHub repository its releases are published from. Everything that shows
// the name to a third party (provider request headers, update checks, log
// prefixes) reads it from here, so the modules that use it carry no name of
// their own.
/** The product's name, as shown. */
export const APP_NAME = 'OpenChat';
/** The GitHub repository releases are published from, as `owner/name`. */
export const GITHUB_REPO = 'cvl121/openchat';
