export interface BunBundleOptions {
  entryPoint?: string
  entryPoints?: string[]
  stdin?: { contents: string; resolveDir: string; loader?: string }
  outfile?: string
  write?: boolean
  target?: "node" | "browser" | "bun"
  format?: "esm" | "iife" | "cjs"
  minify?: boolean
  external?: string[]
  banner?: string | { js: string }
  metafile?: boolean
  jsoncParserEsm?: boolean
  boundaryRoots?: string[]
  loader?: Record<string, string>
  plugins?: unknown[]
}

export interface BunBundleResult {
  text?: string
  inputs: string[]
}

export declare const nativePluginBuild: Readonly<BunBundleOptions>
export declare function bundleWithBun(options: BunBundleOptions): Promise<BunBundleResult>
