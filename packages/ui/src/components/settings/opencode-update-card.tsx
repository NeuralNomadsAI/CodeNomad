import { createEffect, untrack, type Accessor, type Component } from "solid-js"
import { useI18n } from "../../lib/i18n"
import { localOpenCodeSetup, type OpenCodeSetupController } from "../../stores/opencode-setup"
import { OpenCodeSetupPanel } from "./opencode-setup-panel"

export const OpenCodeUpdateCard: Component<{
  controller?: OpenCodeSetupController
  binary?: Accessor<string | undefined>
}> = (props) => {
  const { t } = useI18n()
  createEffect(() => {
    const controller = props.controller ?? localOpenCodeSetup
    untrack(() => { void controller.refresh() })
  })
  return <section class="settings-card">
    <div class="settings-card-header"><div>
      <h3 class="settings-card-title">{t("settings.opencode.update.title")}</h3>
    </div></div>
    <div class="settings-card-body">
      <OpenCodeSetupPanel controller={props.controller} binary={props.binary} />
    </div>
  </section>
}
