const ui = require("@rune/ui");
const codenomad = require("@codenomad");

interface HandoffItem {
  title: string;
  writtenAt: number;
  consumedLabel?: string;
  path: string;
}

interface ProgressItem {
  title: string;
  entry: number;
  time: string;
  path: string;
}

interface DocItem {
  title: string;
  action: "edited" | "read";
  path: string;
}

const handoffs: HandoffItem[] = [
  {
    title: "CodeNomad Rust Rewrite Impact",
    writtenAt: Date.now() - 17 * 60 * 1000,
    consumedLabel: "consumed 2026-12-10",
    path: "dev-docs/PANEL_EXTENSIONS.md",
  },
];

const progress: ProgressItem[] = [
  {
    title: "Right-panel extension primitives",
    entry: 11,
    time: "14:25",
    path: "docs/panel-scripts/codenomad.d.ts",
  },
  {
    title: "Plugin data and action bridge",
    entry: 3,
    time: "12:25",
    path: "packages/server-rs/src/extensions/scripts.rs",
  },
];

const docsTouched: DocItem[] = [
  {
    title: "Panel Extensions Contract",
    action: "edited",
    path: "dev-docs/PANEL_EXTENSIONS.md",
  },
  {
    title: "Extensions User Help",
    action: "read",
    path: "docs/help/en/extensions.md",
  },
];

const openSections: Record<string, boolean> = {
  handoffs: true,
  progress: true,
  docs: true,
};

let copiedPath: string | null = null;
let lastUpdatedAt = Date.now() - 17 * 60 * 1000;

async function copyPath(path: string) {
  const result = await codenomad.clipboard.writeText(path);
  if (result === "copied") {
    copiedPath = path;
  }
}

function openFile(path: string) {
  codenomad.links.open({ file: path });
}

function docRow(title: string, subtitle: string, badgeLabel: string | undefined, path: string) {
  return ui.col({ gap: 4, pad: 8, fill: "inset", border: "border", borderWidth: 1 }, [
    ui.row({ gap: 6, align: "center", justify: "between" }, [
      ui.text(title, { weight: "semibold" }),
      badgeLabel ? ui.badge(badgeLabel, { tone: "success" }) : null,
    ]),
    ui.row({ gap: 6, align: "center" }, [
      ui.text(subtitle, { size: 11, color: "muted" }),
      ui.button(copiedPath === path ? "Copied" : "Copy", {
        label: "Copy path " + path,
        onPress() {
          copyPath(path);
        },
      }),
      ui.button("Open", {
        label: "Open " + path,
        onPress() {
          openFile(path);
        },
      }),
    ]),
    ui.text(path, { size: 11, color: "muted", mono: true }),
  ]);
}

module.exports = {
  badge() {
    const total = handoffs.length + progress.length + docsTouched.length;
    return total > 0 ? String(total) : null;
  },

  render() {
    const updatedClock = codenomad.formatTime(lastUpdatedAt, "time") ?? "";
    const updatedRel = codenomad.formatTime(lastUpdatedAt, "relative") ?? "";

    return ui.col({ gap: 8, pad: 10, h: "full" }, [
      ui.row({ align: "center", justify: "between" }, [
        ui.text("Session Docs", { weight: "semibold" }),
        ui.button("Refresh", {
          onPress() {
            lastUpdatedAt = Date.now();
            copiedPath = null;
          },
        }),
      ]),
      ui.col({ grow: 1, gap: 10, scrollY: true }, [
        ui.section(
          "HANDOFFS",
          {
            open: openSections.handoffs,
            count: String(handoffs.length),
            onToggle() {
              openSections.handoffs = !openSections.handoffs;
            },
          },
          handoffs.map((item) =>
            docRow(
              item.title,
              "written " + (codenomad.formatTime(item.writtenAt, "time") ?? ""),
              item.consumedLabel,
              item.path,
            ),
          ),
        ),
        ui.section(
          "PROGRESS",
          {
            open: openSections.progress,
            count: String(progress.length),
            onToggle() {
              openSections.progress = !openSections.progress;
            },
          },
          progress.map((item) =>
            docRow(item.title, "entry " + item.entry + " · " + item.time, undefined, item.path),
          ),
        ),
        ui.section(
          "DOCS TOUCHED",
          {
            open: openSections.docs,
            count: String(docsTouched.length),
            onToggle() {
              openSections.docs = !openSections.docs;
            },
          },
          docsTouched.map((item) => docRow(item.title, item.action, undefined, item.path)),
        ),
      ]),
      ui.text(
        docsTouched.length + " docs · as of " + updatedClock + (updatedRel ? " (" + updatedRel + ")" : ""),
        { size: 11, color: "muted" },
      ),
    ]);
  },
};
