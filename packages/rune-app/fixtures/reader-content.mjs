import assert from 'node:assert/strict'
import {mkdir,readFile,writeFile} from 'node:fs/promises'
import path from 'node:path'
import sharp from 'sharp'

function readShellGeometry(source) {
  const text = source.replace(/\r\n/g, '\n')
  const scalar = name => {
    const match = text.match(new RegExp(`^pub const ${name}: f32 = (\\d+(?:\\.\\d+)?);$`, 'm'))
    assert(match, `Missing ${name} constant in crates/rune-theme-codenomad/src/shell.rs`)
    const value = Number(match[1])
    assert(Number.isFinite(value), `Invalid ${name} constant: ${match[1]}`)
    return value
  }
  const pair = name => {
    const match = text.match(new RegExp(`^pub const ${name}: \\[f32; 2\\] = \\[(\\d+(?:\\.\\d+)?),\\s*(\\d+(?:\\.\\d+)?)\\];$`, 'm'))
    assert(match, `Missing ${name} constant in crates/rune-theme-codenomad/src/shell.rs`)
    const values = [Number(match[1]), Number(match[2])]
    assert(values.every(Number.isFinite), `Invalid ${name} constant: ${match[0]}`)
    return values
  }
  return {
    minimumSessionCenterWidth: scalar('CENTER_MIN'),
    minimumRightDrawerWidth: pair('PANEL_MIN')[1],
    rightDrawerWidth: pair('PANEL_DEFAULT')[1],
  }
}

// The reference drawer layout: narrowing shrinks the conversation to its minimum, then the right
// panel to its minimum, where it hides; it docks only beside a wanted left panel at full width.
function resolveEmbeddedDrawers(options) {
  const availableWidth = Math.max(0, options.hostWidth - options.minimumCenterWidth)
  const desiredLeftWidth = Math.max(options.minimumLeftWidth, options.leftWidth)
  const desiredRightWidth = Math.max(options.minimumRightWidth, options.rightWidth)
  const left = options.leftOpen && availableWidth >= options.minimumLeftWidth
  const right = options.rightOpen && availableWidth >= options.minimumRightWidth + (options.leftOpen ? desiredLeftWidth : 0)
  const leftWidth = left ? Math.min(desiredLeftWidth, availableWidth) : desiredLeftWidth
  const rightWidth = right ? Math.min(desiredRightWidth, availableWidth - (left ? leftWidth : 0)) : desiredRightWidth
  return { left, right, leftWidth, rightWidth }
}

const root=path.resolve(import.meta.dirname,'../../..')
const cases=[]
for(const [name,width,height,format] of [
  ['small.png',8,4,'png'],['large.png',2048,1536,'png'],['sample.avif',24,12,'avif'],
]){
  const image=sharp({create:{width,height,channels:4,background:{r:32,g:96,b:160,alpha:1}}})
  const bytes=await image[format]().toBuffer()
  cases.push({name,width,height,base64:bytes.toString('base64')})
}
const svg='<svg xmlns="http://www.w3.org/2000/svg" width="16" height="8"><rect width="16" height="8" fill="#2060a0"/></svg>'
cases.push({name:'sample.svg',width:16,height:8,base64:Buffer.from(svg).toString('base64')})
const documents=[
  ['markup.md','# Reader\n\n**safe** [remote](https://example.invalid/never)\n\n![blocked](https://example.invalid/image.png)\n\n<script>never_execute()</script>'],
  ['valid.mmd','flowchart LR\n A-->B\n'],['unsupported.mmd','unknownDiagram\n A-->B\n'],
  ['unreadable.mmd','flowchart LR\n'],
  ['nul.bin',Buffer.from([0,1,255])],['broken.png',Buffer.from('malformed image')],
  ['reader.rs','fn main() {\n    println!("été 日本語 🦀");\n}\n'],
].map(([name,text])=>({name,base64:Buffer.from(text).toString('base64')}))
const target=path.join(root,'packages/rune-app/tests/fixtures/reader-content.json')
const geometry=readShellGeometry(await readFile(path.join(root,'crates/rune-theme-codenomad/src/shell.rs'),'utf8'))
const layouts=[]
for(const wanted of [false,true])for(const hostWidth of [0,390,589,590,591,620,650,1000,400,1000]){
  const input={hostWidth,minimumCenterWidth:geometry.minimumSessionCenterWidth,leftWidth:0,
    rightWidth:geometry.rightDrawerWidth,minimumLeftWidth:0,minimumRightWidth:geometry.minimumRightDrawerWidth,leftOpen:false,rightOpen:wanted}
  const expected=resolveEmbeddedDrawers(input)
  layouts.push({hostWidth,wanted,pinned:expected.right,width:expected.rightWidth})
}
await mkdir(path.dirname(target),{recursive:true})
await writeFile(target,JSON.stringify({encoder:{sharp:sharp.versions.sharp,vips:sharp.versions.vips},images:cases,documents,layouts},null,2)+'\n')
console.log(target)
