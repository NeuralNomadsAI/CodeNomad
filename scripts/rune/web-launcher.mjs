import assert from 'node:assert/strict'
import path from 'node:path'

async function navigate(page, target, expected, action) {
  const [listing] = await Promise.all([
    page.waitForResponse(response => {
      const url = new URL(response.url())
      return response.request().method() === 'GET' && url.pathname === '/api/filesystem' &&
        url.searchParams.get('includeFiles') === '' && url.searchParams.get('path') === target
    }),
    action(),
  ])
  assert.equal(listing.status(), 200)
  assert.equal((await listing.json()).metadata.displayPath, expected)
}

export async function browseProject(page, messages, project, activate) {
  const folder = path.basename(project)
  const sources = page.getByRole('region', {name: messages['folderSelection.browseMenu.title'], exact: true})
  const press = (name, role = 'button', scope = page) =>
    activate(scope.getByRole(role, {name, exact: true, disabled: false}), name, role)
  const waitFolder = expected => page.waitForFunction(
    ({label, expected}) => [...document.querySelectorAll('[data-rune-a11y] [role="textbox"],textarea:focus,input[type="text"]:focus')]
      .some(el => el.getAttribute('aria-label') === label && (el.value ?? el.textContent) === expected),
    {label: messages['directoryBrowser.currentFolder.inputAriaLabel'], expected},
    {timeout: 15_000},
  )
  const root = path.dirname(project)
  await navigate(page, null, root, () => press(messages['hotkeys.action.browse-folder'], 'button', sources))
  await waitFolder(root)
  await navigate(page, folder, project, () => press(folder, 'option'))
  await waitFolder(project)
  await page.getByRole('button', {name: messages['directoryBrowser.goToParent'], exact: true, disabled: false}).waitFor()
  await press(messages['directoryBrowser.openCurrent'])
}

export async function openTypedProject(page, messages, project, press) {
  const mirror = page.locator('[data-rune-a11y]')
  const button = key => mirror.getByRole('button', {name: messages[key], exact: true})
  await press(button('folderSelection.browseMenu.thisComputer'))
  await mirror.getByRole('option', {name: path.basename(project), exact: true}).waitFor()
  const label = messages['directoryBrowser.currentFolder.inputAriaLabel']
  const input = page.locator('textarea:focus,input[type="text"]:focus').and(page.getByRole('textbox', {name: label, exact: true}))
  for (let i = 0; i < 64 && !await input.count(); i++) {
    await page.keyboard.press('Tab')
    await page.waitForTimeout(20)
  }
  await input.fill(project)
  assert.equal(await input.inputValue(), project)
  // Enter navigates inside the directory browser; only Open creates the workspace.
  await navigate(page, project, project, () => page.keyboard.press('Enter'))
  await mirror.getByRole('button', {name: messages['directoryBrowser.goToParent'], exact: true, disabled: false}).waitFor()
  await press(button('directoryBrowser.openCurrent'))
}
