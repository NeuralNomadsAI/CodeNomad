/**
 * Checks slash-command arguments that go into a shell command: plain words only
 * (letters, digits and . _ : / -, none starting with "-"), so no shell syntax or options.
 */
export function plainWords(args: string): string {
  if (args && !/^\w[\w.:/-]*( +\w[\w.:/-]*)*$/.test(args)) {
    throw new Error("arguments can only contain plain words")
  }
  return args
}
