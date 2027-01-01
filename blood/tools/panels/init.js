// The panel of ../panels.ps1: one button for each thing only the window does, and the viewport of viewport-plugin.js.
const ui = require("@rune/ui");
const codenomad = require("@codenomad");

const said = {};
const item = { kind: "issue", number: 7, repository: "github.com/example/trial" };
const asks = {
  Copy: () => codenomad.clipboard.writeText("copied by a panel"),
  Prefill: () => codenomad.composer.prefill({ text: "From the trial panel. " }),
  "Open file": () => codenomad.links.open({ file: "README.md", line: 2 }),
  "Open missing SideCar": () => codenomad.links.open({ sidecar: "nobody" }),
  "Open SideCar": () => codenomad.links.open({ sidecar: "trial" }),
  "Open preview": () => codenomad.links.open({ preview: "http://127.0.0.1:9/" }),
  "Refused link": () => codenomad.links.open({ url: "file:///c:/" }),
  Worktree: () => codenomad.worktrees.open(item),
};
let frames = 0;
let heard = 0;

async function watch() {
  const answer = await codenomad.viewport.frame({ integration: "trial" });
  if (answer && answer.status === "ok") frames += 1;
}
codenomad.worktrees.changed.Connect(() => { heard += 1; });
task.spawn(watch);

module.exports = {
  badge: () => (frames > 0 ? String(frames) : null),
  render: () => ui.col({ w: "full", pad: 8, gap: 6 }, [
    ...Object.keys(asks).map((name) => ui.row({ key: name, gap: 8, align: "center" }, [
      ui.button(name, { async onPress() { said[name] = "asked"; said[name] = String(await asks[name]()); } }),
      ui.text(`${name}: ${said[name] || "-"}`, { size: 12 }),
    ])),
    ui.button("Next frame", { onPress: watch }),
    ui.text(`frames: ${frames}, worktree changes: ${heard}`, { size: 12 }),
    ui.viewport({ integration: "trial", w: "full", aspect: 2, label: "Trial viewport" }, []),
  ]),
};
