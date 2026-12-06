import Switch from "@suid/material/Switch"
import { Show, type Component } from "solid-js"
import { SettingsInfoTip } from "./settings-info-tip"
import type { HelpDestination } from "../../lib/help-url"

interface SettingsSwitchProps {
  checked: boolean
  /** Accessible name; the visible row title usually carries the same text. */
  label: string
  disabled?: boolean
  describedBy?: string
  onChange: (checked: boolean) => void
}

/** The checked colour of an accent switch: the theme accent, as CSS, so palettes apply. */
export const ACCENT_SWITCH_SX = {
  "& .MuiSwitch-switchBase.Mui-checked": { color: "var(--accent-primary)" },
  "& .MuiSwitch-switchBase.Mui-checked + .MuiSwitch-track": { backgroundColor: "var(--accent-primary)" },
}

/** On/off control for a lone setting, in the plain accent color. */
export const SettingsSwitch: Component<SettingsSwitchProps> = (props) => (
  <Switch
    class="settings-switch"
    checked={props.checked}
    disabled={props.disabled}
    size="small"
    sx={ACCENT_SWITCH_SX}
    inputProps={{ role: "switch", "aria-label": props.label, "aria-describedby": props.describedBy }}
    onChange={(_event, checked) => props.onChange(Boolean(checked))}
  />
)

interface SettingsChoiceRowProps {
  checked: boolean
  title: string
  caption?: string
  /** Inline save error shown beneath the row title/caption. */
  error?: string
  /** Secondary explanation behind an "i" beside the title instead of a caption. */
  info?: string
  help?: HelpDestination
  disabled?: boolean
  /** Keeps focus and Tab order while refusing duplicate toggles during a save. */
  busy?: boolean
  onChange: (checked: boolean) => void
}

/** One on/off setting among several grouped ones: a checkbox in the row's control column. */
export const SettingsChoiceRow: Component<SettingsChoiceRowProps> = (props) => (
  <label class="settings-toggle-row settings-choice-row" classList={{ "opacity-60": Boolean(props.disabled) }}>
    <span>
      <span class="settings-toggle-title">{props.title}<Show when={props.info}>{(info) => <SettingsInfoTip text={info()} help={props.help} />}</Show></span>
      <Show when={props.caption}><span class="settings-toggle-caption">{props.caption}</span></Show>
      <Show when={props.error}><span role="alert" class="settings-toggle-caption">{props.error}</span></Show>
    </span>
    <input
      type="checkbox"
      aria-label={props.title}
      aria-disabled={props.busy || undefined}
      checked={props.checked}
      disabled={props.disabled}
      onChange={(event) => {
        const next = event.currentTarget.checked
        // The owner's value stays authoritative until it confirms the change.
        event.currentTarget.checked = props.checked
        if (props.busy) return
        props.onChange(next)
      }}
    />
  </label>
)
