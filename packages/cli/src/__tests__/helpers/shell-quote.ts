/**
 * Wrap a string as one POSIX shell token for a test that builds a shell command line: single
 * quotes, with an embedded `'` emitted as `'\''`. The result carries its own quotes.
 */
export function shellSingleQuote(value: string): string {
  return `'${value.replaceAll("'", "'\\''")}'`;
}
