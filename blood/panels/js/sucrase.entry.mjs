import { transform } from "sucrase/dist/esm/index.js";
globalThis.__transform = (path, source) => {
  const ts = /\.tsx?$/.test(path), jsx = /\.[jt]sx$/.test(path);
  const transforms = ["imports"];
  if (ts) transforms.push("typescript");
  if (jsx) transforms.push("jsx");
  return transform(source, { transforms, filePath: path, production: true, jsxPragma: "__rune_jsx", jsxFragmentPragma: "__rune_frag", disableESTransforms: true, preserveDynamicImport: true }).code;
};
