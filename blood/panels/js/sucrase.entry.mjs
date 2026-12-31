import { transform } from "sucrase/dist/esm/index.js";
import { parse } from "sucrase/dist/esm/parser/index.js";
import { TokenType as T } from "sucrase/dist/esm/parser/tokenizer/types.js";

// Sucrase compiles or drops these silently; PsychoScript refuses them, in these words.
const ENUM = "TypeScript enums are not supported. Use a plain object instead.";
const SPACE = "TypeScript namespaces with runtime values are not supported.";
const TYPES = new Set(["export", "type", "interface", "declare", "namespace", "module"]);
const VALUES = new Set([T._const, T._let, T._var, T._function, T._class, T._enum]);
const ACCESS = new Set([T._public, T._private, T._protected, T._readonly, T._override]);
const ENDS = new Set([T.name, T.parenR, T.bracketR, T.braceR, T.string, T.num, T._this, T._super, T._function, T._class, T.greaterThan]);

function refusal(source, jsx) {
  const all = parse(source, jsx, true, false).tokens, text = (t) => t ? source.slice(t.start, t.end) : "";
  // The index after the bracket that closes the one at `i`.
  const past = (i, open, close) => { for (let depth = 0; i < all.length; i++) if (all[i].type === open) depth++; else if (all[i].type === close && --depth === 0) return i + 1; return i; };
  for (let i = 0; i < all.length; i++) {
    const t = all[i], prev = all[i - 1], next = all[i + 1], found = (why) => `SyntaxError: ${why} (line ${source.slice(0, t.start).split("\n").length})`;
    if (t.type === T.at) return found("Decorators are not supported.");
    if (t.type === T.lessThan && t.isType && !jsx && !(prev && ENDS.has(prev.type) && text(prev) !== "await")) {
      // `<T>(x) => x` is a generic arrow; anything else here asserts a type.
      let j = past(i, T.lessThan, T.greaterThan), arrow = false;
      if (all[j]?.type === T.parenL) { j = past(j, T.parenL, T.parenR); while (all[j]?.isType) j++; arrow = all[j]?.type === T.arrow; }
      if (!arrow) return found("Angle-bracket type assertions are not supported. Use 'as' instead.");
    }
    if (t.isType) {
      const space = /^(namespace|module|global)$/, own = space.test(text(t)), ambient = text(t) === "declare" && space.test(text(next));
      if (!own && !ambient || next?.type !== T.name && next?.type !== T.string) continue;
      let j = i + 1; while (all[j]?.type === T.name || all[j]?.type === T.string || all[j]?.type === T.dot) j++;
      if (all[j]?.type !== T.braceL) continue;
      const end = past(j, T.braceL, T.braceR);
      for (let k = j + 1, depth = 1; own && k < end - 1; k++) {
        const x = all[k], before = all[k - 1], starts = depth === 1 && (k === j + 1 || before.type === T.semi || before.type === T.braceR);
        if (VALUES.has(x.type) && text(before) !== "declare" && before.type !== T._const || starts && x.type !== T.semi && !TYPES.has(text(x))) return found(SPACE);
        if (x.type === T.braceL) depth++; else if (x.type === T.braceR) depth--;
      }
      i = end - 1;
      continue;
    }
    if (t.type === T._enum) return found(ENUM);
    if (t.type === T._export && next?.type === T.eq) return found("TypeScript 'export =' declarations are not supported.");
    if (t.type === T._import && (all[i + 2]?.type === T.eq || (text(next) === "type" && all[i + 3]?.type === T.eq))) return found("TypeScript 'import =' declarations are not supported.");
    if (ACCESS.has(t.type) && (prev?.type === T.parenL || prev?.type === T.comma || ACCESS.has(prev?.type)) && next?.type !== T.comma && next?.type !== T.parenR)
      return found("TypeScript parameter properties are not supported. Declare and assign the field in the constructor instead.");
  }
}

globalThis.__transform = (path, source) => {
  const ts = /\.tsx?$/.test(path), jsx = /\.[jt]sx$/.test(path);
  const transforms = ["imports"];
  if (ts) transforms.push("typescript");
  if (jsx) transforms.push("jsx");
  const why = ts && refusal(source, jsx);
  if (why) throw new Error(why);
  return transform(source, { transforms, filePath: path, production: true, jsxPragma: "__rune_jsx", jsxFragmentPragma: "__rune_frag", disableESTransforms: true, preserveDynamicImport: true }).code;
};
