/**
 * URL of a stored image in the TV webview. Tauri serves the `artwork` scheme (registered in
 * `src-tauri/src/artwork_scheme.rs`) as `artwork://localhost/<id>` on Linux, the only target
 * of the TV app. The id is the content hash returned by the artwork store; the phone remote
 * uses the authenticated `GET /api/v1/artwork/{id}` route instead.
 */
export function artworkUrl(id: string): string {
  return `artwork://localhost/${encodeURIComponent(id)}`;
}
