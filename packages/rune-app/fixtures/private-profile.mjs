import {mkdir} from 'node:fs/promises'
import path from 'node:path'
import {fixtureSystemEnvironment,setFixtureSubprocessEnvironment} from '../../../scripts/native-fixture-root.mjs'
export {fixtureSystemEnvironment}
export async function privateEnvironment(profile) {
  const env=fixtureSystemEnvironment()
  for(const [name,relative] of Object.entries({HOME:'home',USERPROFILE:'home',APPDATA:'home/AppData/Roaming',LOCALAPPDATA:'home/AppData/Local',
    XDG_CONFIG_HOME:'xdg/config',XDG_DATA_HOME:'xdg/data',XDG_STATE_HOME:'xdg/state',XDG_CACHE_HOME:'xdg/cache',TEMP:'tmp',TMP:'tmp',TMPDIR:'tmp',CLI_CONFIG:'config',RUNE_STATE_DIR:'rune-state'})) {
    env[name]=path.join(profile,relative);await mkdir(env[name],{recursive:true})
  }
  return setFixtureSubprocessEnvironment({...env,CODENOMAD_REMOTE_CONTROL:'disabled',CODENOMAD_PROFILE:'trial-rune-fixture',RUST_BACKTRACE:'1'},profile)
}
