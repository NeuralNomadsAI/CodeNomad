/**
 * Ambient TypeScript definitions for CodeNomad right-panel extensions (`@rune/ui` and `@codenomad`).
 *
 * Include this file in your panel project's `tsconfig.json` (`"files"` / `"include"`) or via
 * `/// <reference path="..." />` for editor autocomplete and `tsc --noEmit` checking (install
 * `@types/node` if your panel uses CommonJS `require(...)` and `module.exports`).
 * CodeNomad transpiles `.ts`/`.tsx` modules directly inside its sandboxed PsychoScript runtime.
 */

declare module "@rune/ui" {
  export type UiNode = object | null | undefined | false;
  export type UiChildren = UiNode | readonly UiNode[];

  export type ColorRole =
    | "background"
    | "surface"
    | "inset"
    | "control"
    | "hover"
    | "text"
    | "muted"
    | "border"
    | "accent"
    | "danger"
    | "success"
    | "warning";

  export type SizeValue = number | "full" | `${number}%`;

  export interface HoverEvent {
    kind: "hover";
    entered: boolean;
    key?: string;
  }

  export interface VisibleRowsEvent {
    kind: "visible-rows";
    first: number;
    last: number;
  }

  export interface StyleProps {
    key?: string;
    w?: SizeValue;
    h?: SizeValue;
    minW?: number;
    minH?: number;
    maxW?: number;
    maxH?: number;
    grow?: number;
    shrink?: boolean;
    pad?: number;
    px?: number;
    py?: number;
    pt?: number;
    pr?: number;
    pb?: number;
    pl?: number;
    m?: number;
    mx?: number;
    my?: number;
    mt?: number;
    mr?: number;
    mb?: number;
    ml?: number;
    gap?: number;
    align?: "start" | "center" | "end" | "stretch";
    justify?: "start" | "center" | "end" | "between";
    center?: boolean;
    wrap?: boolean;
    cols?: number;
    aspect?: number;
    fill?: ColorRole | string;
    hover?: ColorRole | string;
    press?: ColorRole | string;
    border?: ColorRole | string;
    borderWidth?: number;
    outline?: ColorRole | string;
    outlineWidth?: number;
    radius?: number;
    corners?: readonly [number, number, number, number];
    opacity?: number;
    clip?: boolean | number;
    scrollY?: boolean;
    scrollX?: boolean;
    stickBottom?: boolean;
    role?: string;
    label?: string;
    help?: string;
    selected?: boolean;
    focusable?: boolean;
    disabled?: boolean;
    cursor?: string;
    onPress?: () => void;
    onHover?: (event: HoverEvent) => void;
    onScroll?: (event: Record<string, unknown>) => void;
  }

  export interface TextProps extends StyleProps {
    color?: ColorRole | string;
    size?: number;
    weight?: "regular" | "medium" | "semibold" | "bold" | number;
    lineHeight?: number;
    tracking?: number;
    mono?: boolean;
    tabular?: boolean;
    noWrap?: boolean;
    truncate?: boolean;
    selectable?: boolean;
    textAlign?: "start" | "center" | "end";
    maxLines?: number;
    fadeOut?: boolean;
  }

  export interface VirtualListProps extends StyleProps {
    count: number;
    estimatedRowHeight?: number;
    version?: number;
    renderRow: (index: number) => UiNode;
    rowKey?: (index: number) => string;
    rowVersions?: readonly number[];
    onVisibleRows?: (event: VisibleRowsEvent) => void;
    scrollToIndex?: number;
  }

  export interface ButtonProps {
    /** Accessible name when the visible label is a symbol (for example an icon glyph). */
    label?: string;
    disabled?: boolean;
    onPress?: () => void;
  }

  export interface ChoiceProps {
    label: string;
    options: readonly string[];
    /** 0-based active option index. */
    selected?: number | null;
    onChange?: (event: { index: number }) => void;
  }

  export type BadgeTone = "neutral" | "muted" | "accent" | "success" | "warning" | "danger";

  export interface BadgeProps {
    label?: string;
    tone?: BadgeTone;
  }

  export interface SectionProps {
    title?: string;
    open?: boolean;
    count?: string | number;
    onToggle?: () => void;
  }

  export interface FieldProps {
    key: string;
    value?: string;
    label: string;
    placeholder?: string;
    rows?: number;
    disabled?: boolean;
    onChange?: (event: { text: string }) => void;
  }

  export interface ImageTarget {
    messageID: string;
    part: number;
    index: number;
    digest: string;
  }

  export interface ImageProps {
    target: ImageTarget;
    thumbnail?: boolean;
    contain?: boolean;
    label: string;
    size?: number;
  }

  export interface ViewportPressEvent {
    x: number;
    y: number;
    width: number;
    height: number;
  }

  export interface ViewportDragEvent {
    phase: "down" | "move" | "up";
    button: "left" | "right" | "middle";
    shift: boolean;
    alt: boolean;
    ctrl: boolean;
    cancelled?: boolean;
    x: number;
    y: number;
    dx: number;
    dy: number;
    totalDx: number;
    totalDy: number;
    width: number;
    height: number;
  }

  export interface ViewportZoomEvent {
    dx: number;
    dy: number;
    factor: number;
    x: number;
    y: number;
  }

  export interface ViewportProps {
    integration: string;
    label: string;
    aspect?: number;
    onPress?: (event: ViewportPressEvent) => void;
    onDrag?: (event: ViewportDragEvent) => void;
    onZoom?: (event: ViewportZoomEvent) => void;
  }

  export function col(children?: readonly UiNode[]): UiNode;
  export function col(props: StyleProps, children?: readonly UiNode[]): UiNode;
  export function row(children?: readonly UiNode[]): UiNode;
  export function row(props: StyleProps, children?: readonly UiNode[]): UiNode;
  export function box(children?: readonly UiNode[]): UiNode;
  export function box(props: StyleProps, children?: readonly UiNode[]): UiNode;
  export function spacer(props?: StyleProps): UiNode;
  export function text(content: string, props?: TextProps): UiNode;
  export function rich(runs: readonly unknown[], props?: TextProps): UiNode;
  export function virtualList(props: VirtualListProps): UiNode;
  export function each<T>(
    items: readonly T[],
    key: string | ((item: T, index: number) => string),
    version: string | ((item: T, index: number) => string | number),
    build: (item: T, index: number) => UiNode,
  ): UiNode[];
  export function hex(color: `#${string}`): string;

  export function button(label: string, props?: ButtonProps): UiNode;
  export function button(props: ButtonProps): UiNode;
  export function choice(props: ChoiceProps): UiNode;
  export function badge(label: string, props?: BadgeProps): UiNode;
  export function badge(props: BadgeProps): UiNode;
  export function section(title: string, props?: SectionProps, children?: UiChildren): UiNode;
  export function section(props: SectionProps, children?: UiChildren): UiNode;
  export function field(props: FieldProps): UiNode;
  export function image(props: ImageProps, fallback?: UiChildren): UiNode;
  export function viewport(props: ViewportProps, fallback?: UiChildren): UiNode;
}

declare module "@codenomad" {
  export interface Signal<T = void> {
    Connect(listener: (value: T) => void): { Disconnect(): void };
  }

  export interface PanelContext {
    sessionId: string | null;
    locale: string;
    appearance: "dark" | "light";
    layout: "docked" | "floating";
    wide: boolean;
  }

  export type TimeFormatStyle = "time" | "date" | "relative" | "medium";

  /** Current session context, language, appearance and layout. */
  export function context(): PanelContext;
  /** Fires whenever `context()` changes (session switch, theme, language, layout). */
  export const contextChanged: Signal<PanelContext>;
  /** Localizes a Unix timestamp (ms) into `"time"`, `"date"`, `"relative"`, or `"medium"` text. */
  export function formatTime(ms: number, style?: TimeFormatStyle): string;

  /** Available with `"panel.preferences"` permission. */
  export const preferences: {
    get(): Promise<Record<string, unknown> | null>;
    set(values: Record<string, unknown>): Promise<"saved" | "invalid" | "too-large" | null>;
  };

  /** Available with `"panel.clipboard"` permission. */
  export const clipboard: {
    writeText(
      input: string | { text: string },
    ): Promise<"copied" | "invalid" | "too-large" | "unavailable">;
  };

  export type LinkTarget =
    | { url: string }
    | { file: string; line?: number }
    | { preview: string }
    | { sidecar: string };

  /** Available with `"panel.links"` permission. */
  export const links: {
    open(target: LinkTarget): Promise<"opened" | "invalid" | "rate-limited" | "not-found" | "unavailable">;
  };

  /** Available with `"composer.prefill"` permission. */
  export const composer: {
    prefill(input: {
      text: string;
      refs?: readonly Record<string, unknown>[];
    }): Promise<"added" | "invalid" | "cancelled">;
  };

  /** Available with `"panel.notes"` permission. */
  export const notes: {
    get(): Promise<{ note: { text: string; revision: number } | null } | null>;
    set(input: { text: string; revision: number; sessionID?: string }): Promise<Record<string, unknown> | null>;
    list(cursor?: string): Promise<Record<string, unknown> | null>;
    delete(input: { sessionID: string; revision: number }): Promise<{ status: "deleted" | "conflict" } | null>;
    open(sessionID: string): Promise<{ opened: boolean; sessionID?: string } | null>;
    changed: Signal<void>;
  };

  /** Available with `"plugin.data"` and/or `"plugin.actions"` permissions. */
  export interface PluginDataResponse<T = unknown> {
    scope: "session" | "global";
    data: T | null;
    revision: number;
    updatedAt: number | null;
  }

  export interface PluginChangedEvent {
    scope: "session" | "global";
    sessionId: string | null;
  }

  export interface PluginActionResponse<T = unknown> {
    status: "ok" | "unavailable";
    result?: T;
  }

  export const plugin: {
    getData<T = unknown>(input?: { scope?: "session" | "global" }): Promise<PluginDataResponse<T> | null>;
    action<T = unknown>(input: { action: string; payload?: unknown }): Promise<PluginActionResponse<T> | null>;
    changed: Signal<PluginChangedEvent>;
  };

  /** Available with `"session.images.read"` permission. */
  export const images: {
    status(): Promise<Record<string, unknown> | null>;
    list(cursor?: string): Promise<Record<string, unknown> | null>;
    changed: Signal<{ gallery: boolean; status: boolean }>;
  };

  /** Available with `"images.conversation"` permission. */
  export const conversation: {
    status(): Promise<Record<string, unknown> | null>;
    open(): Promise<{ opened: boolean; created: boolean; sessionID: string | null } | null>;
    startNew(): Promise<{ opened: boolean; created: boolean; sessionID: string | null } | null>;
  };

  export interface WorkItemTarget {
    kind: "issue" | "pullRequest";
    number: number;
    /** `"host/path"` string formed from `repository.host + "/" + repository.path`. */
    repository: string;
  }

  /** Available with `"repository.workItems.read"` permission. */
  export const workItems: {
    list(input: {
      kind: "issue" | "pullRequest";
      query?: string;
      page?: number;
    }): Promise<Record<string, unknown> | null>;
    open(target: WorkItemTarget): Promise<"opened" | "unavailable" | Record<string, unknown> | null>;
  };

  export type WorktreeOpenStatus =
    | "opened"
    | "current"
    | "cancelled"
    | "conflict"
    | "no-session"
    | "busy"
    | "changed"
    | "unavailable";

  /** Available with `"repository.worktrees.read"` / `"repository.worktrees.write"` permissions. */
  export const worktrees: {
    list(): Promise<Record<string, unknown> | null>;
    open(target: WorkItemTarget): Promise<WorktreeOpenStatus>;
    changed: Signal<void>;
  };

  /** Available with `"integration.viewport"` permission. */
  export const viewport: {
    state(input: { integration: string }): Promise<Record<string, unknown> | null>;
    frame(input: { integration: string; width?: number; height?: number }): Promise<Record<string, unknown> | null>;
    input(input: Record<string, unknown>): Promise<Record<string, unknown> | null>;
    changed: Signal<{ integration: string; state?: Record<string, unknown>; disconnected?: true }>;
  };

  /** Shape exported by a panel's entry module (`module.exports`). */
  export interface CodeNomadPanelModule {
    /** Renders the panel UI tree. */
    render(): import("@rune/ui").UiNode;
    /** Optional short tab badge (up to 8 characters), or null/empty to hide. */
    badge?(): string | number | null | undefined;
  }
}
