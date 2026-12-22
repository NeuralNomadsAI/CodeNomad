import assert from 'node:assert/strict'
import path from 'node:path'

export async function markerFilters(page, messages, url, project, {touch, pages, attestedPatch}) {
  assert(typeof attestedPatch==='function','Attested PATCH helper required for markerFilters')
  const mirror=page.locator('[data-rune-a11y]')
  const rail=mirror.getByRole('navigation',{name:messages['messageTimeline.ariaLabel']})
  const reason=rail.getByRole('button',{name:messages['messageBlock.reasoning.thinkingLabel'],exact:true})
  const tool=rail.getByRole('button',{name:'read',exact:true})
  const system=rail.getByRole('button',{name:messages['messageBlock.system.label'],exact:true})
  const compact=rail.getByRole('button',{name:messages['messageTimeline.segment.compaction.label'],exact:true})
  const title=messages['transcriptFilters.title']
  const thinking=messages['settings.behavior.expansionDefaults.thinking']
  const name=key=>messages[`transcriptFilters.${key}`].replace('{name}',thinking)
  const button=label=>mirror.getByRole('button',{name:label,exact:true})
  const press=async locator=>{
    await locator.waitFor()
    const box=await locator.boundingBox()
    assert(box)
    const [x,y]=[box.x+box.width/2,box.y+box.height/2]
    if(touch)await page.touchscreen.tap(x,y)
    else await page.mouse.click(x,y)
  }
  const top=async()=>{
    const box=await rail.boundingBox()
    assert(box)
    await page.mouse.move(box.x+box.width/3,box.y+12)
    await page.mouse.wheel(0,-100000)
    await tool.waitFor()
    await reason.first().waitFor()
    await system.waitFor()
  }
  const update=async(show, everything=true)=>{
    const settings={showThinkingBlocks:show}
    if(everything)Object.assign(settings,{systemMessagesVisibility:show?'expanded':'hidden',
      toolCallExpansionDefaults:{tools:{read:show?'expanded':'hidden'}}})
    const response=await attestedPatch('/api/storage/config/ui',{settings})
    assert(response.ok,`The private fixture can save transcript visibility (status ${response.status})`)
  }
  const before=page.viewportSize()
  const right=touch&&await rail.evaluate(node=>node.getBoundingClientRect().right)
  const closed=[]
  if(touch){
    await page.setViewportSize({width:390,height:844})
    await rail.waitFor({state:'detached'})
    await page.setViewportSize({width:844,height:390})
    for(const label of ['window.menu.leftPanel','window.menu.rightPanel']){
      const toggle=button(messages[label])
      if(await toggle.getAttribute('aria-expanded')==='true'){
        await press(toggle)
        closed.push(toggle)
      }
    }
  }
  const refreshed=async()=>{
    const response=await page.waitForResponse(res=>res.ok()&&res.url().endsWith('/session-history/window'))
    assert.deepEqual(response.request().postDataJSON(),{sessionID:'ses_existing',target:{kind:'latest'}})
    assert.equal((await response.json()).status,'window')
  }
  let filtersChecked=false
  try{
    await rail.waitFor()
    await top()
    const count=pages()
    await press(button(title))
    const popup=mirror.getByRole('dialog',{name:title})
    await popup.waitFor()
    const shown=popup.getByRole('button',{name:name('hide'),exact:true})
    await shown.waitFor()
    // App focus is on the active application canvas; walk real Tab stops to the visibility button.
    const focusedLabel=()=>page.evaluate(()=>{
      const active=document.activeElement
      if(active?.tagName!=='CANVAS'||active.getAttribute('role')!=='application')return null
      const key=active.getAttribute('aria-activedescendant')
      const desc=key?document.getElementById(key):null
      if(!desc||(desc.getAttribute('role')!=='button'&&desc.localName!=='button'))return null
      return (desc.getAttribute('aria-label')??desc.textContent??'').trim()
    })
    for(let n=0;n<12&&await focusedLabel()!==name('hide');n++){
      await page.keyboard.press('Tab')
      await page.evaluate(()=>new Promise(requestAnimationFrame))
    }
    assert.equal(await focusedLabel(),name('hide'))
    await Promise.all([
      refreshed(),
      page.waitForResponse(res=>res.ok()&&res.url().endsWith('/api/storage/config/ui?conditional=atomic-v1')&&res.request().method()==='PATCH'),
      page.keyboard.press('Enter'),
    ])
    await popup.getByRole('button',{name:name('show'),exact:true}).waitFor()
    await page.keyboard.press('Escape')
    await popup.waitFor({state:'detached'})
    await reason.first().waitFor({state:'detached'})
    assert.equal(pages(),count+1,'Keyboard filters must refresh the current window without paging')
    await Promise.all([refreshed(),update(true,false)])
    await reason.first().waitFor()
    if(!touch){
      const tab=mirror.getByRole('tab',{name:path.basename(project),exact:true})
      await press(button(messages['instanceTabs.new.ariaLabel']))
      const blank=mirror.getByRole('tab',{name:messages['newTab.title'],exact:true})
      await blank.and(mirror.locator('[aria-selected="true"]')).waitFor()
      const [updated]=await Promise.all([
        page.waitForResponse(res=>res.ok()&&res.url().endsWith('/api/storage/config/ui?authoritative=1')&&res.request().method()==='GET'),
        update(false),
      ])
      assert.equal((await updated.json()).settings.showThinkingBlocks,false)
      await press(tab)
      await tab.and(mirror.locator('[aria-selected="true"]')).waitFor()
      await rail.waitFor()
      const box=await rail.boundingBox()
      assert(box)
      await page.mouse.move(box.x+10,box.y+10)
      await page.mouse.wheel(0,-100000)
      await compact.waitFor()
      await tool.waitFor({state:'detached'})
      await system.waitFor({state:'detached'})
      assert.equal(await reason.count(),0,'The existing tab must reflect filters saved while it was inactive')
    }
    filtersChecked=true
  }finally{
    if(!touch)await Promise.all([filtersChecked&&refreshed(),update(true)])
    else if(!filtersChecked)await update(true,false)
    if(touch){
      // Touch panels remember their state per orientation.
      for(const toggle of closed){
        await press(toggle)
        await toggle.and(mirror.locator('[aria-expanded="true"]')).waitFor()
      }
      await page.setViewportSize(before)
      // The canvas can resize before the mirror publishes the new text bounds.
      await page.waitForFunction(({width,height,right})=>{
        const canvas=(document.querySelector('canvas[role="application"]')??document.querySelector('canvas'))?.getBoundingClientRect()
        const nav=document.querySelector('[data-rune-a11y] nav')?.getBoundingClientRect()
        return canvas&&nav&&Math.abs(canvas.width-width)<=1&&Math.abs(canvas.height-height)<=1&&Math.abs(nav.right-right)<=2
      },{...before,right})
    }
  }
}
