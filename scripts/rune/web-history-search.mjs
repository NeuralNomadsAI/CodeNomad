import assert from 'node:assert/strict'
import {installPngReader} from './png-pixels.mjs'

export async function historySearch(page, messages, touch, {holdNextAnchor, holdNextPreview, attestedPatch}) {
  assert(typeof attestedPatch==='function','Attested PATCH helper required for historySearch')
  const viewport=page.viewportSize()
  const cdp=touch&&await page.context().newCDPSession(page)
  const resize=async size=>{
    const cur=page.viewportSize()
    const changed=!cur||cur.width!==size.width||cur.height!==size.height
    const prev=await page.evaluate(()=>[...document.querySelectorAll('[data-rune-a11y] > button')].map(el=>el.style.cssText).join('|'))
    await page.setViewportSize(size)
    await page.waitForFunction(({width,height,prev,changed})=>{
      const canvas=document.querySelector('canvas')
      const box=canvas?.getBoundingClientRect()
      if(!box||Math.abs(box.width-width)>1||Math.abs(box.height-height)>1)return false
      if(!canvas.width||!canvas.height||Math.abs(canvas.width/canvas.height-width/height)>=0.05)return false
      const buttons=[...document.querySelectorAll('[data-rune-a11y] > button')]
      if(!buttons.length)return false
      const maxRight=Math.max(...buttons.map(el=>el.getBoundingClientRect().right))
      if(maxRight<width-32||maxRight>width+2)return false
      return !changed||buttons.map(el=>el.style.cssText).join('|')!==prev
    },{...size,prev,changed},{timeout:15_000})
    await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))))
  }
  const landscape={width:844,height:390}
  if(touch)await resize(landscape)
  const activate=async locator=>{
    if(!touch)return locator.click({force:true})
    await locator.waitFor()
    const box=await locator.boundingBox()
    assert(box&&box.y>=0&&box.y+box.height<=page.viewportSize().height,'Tap target must be on screen')
    await page.touchscreen.tap(box.x+box.width/2,box.y+box.height/2)
  }
  const press=(root,key)=>activate(root.getByRole('button',{name:messages[key]??key,exact:true}))
  await press(page,'messageSection.search.ariaLabel')
  const search=page.getByRole('region',{name:messages['messageSection.search.ariaLabel']})
  const input=page.locator('input[type="search"]').and(page.getByRole('searchbox',{name:messages['messageSection.search.ariaLabel'],exact:true}))
  await input.waitFor({state:'attached'})
  assert.equal(await input.evaluate(el=>el.inputMode),'search')
  assert.equal(await input.getAttribute('enterkeyhint'),'search')
  await input.fill('Ex')
  const minimum=messages['messageSection.search.count.minChars'].replace('{count}','3')
  await search.getByText(minimum,{exact:true}).waitFor()
  await search.locator('[aria-live="polite"]').filter({hasText:minimum}).waitFor({state:'attached'})
  const focusLabel=label=>page.waitForFunction(expected=>{
    const active=document.activeElement
    const id=active?.getAttribute('aria-activedescendant')
    return (id?document.getElementById(id):active)?.getAttribute('aria-label')===expected
  },label)
  const scopeLabel=`${messages['history.scope']}: ${messages['history.session']}`
  const focusOpen=async()=>{
    await page.keyboard.press('Control+f')
    await focusLabel(messages['messageSection.search.ariaLabel'])
    for(let i=0;i<9;i++){
      await page.keyboard.press('Tab')
      await page.evaluate(()=>new Promise(requestAnimationFrame))
      const label=await page.evaluate(()=>{
        const id=document.activeElement?.getAttribute('aria-activedescendant')
        return (id?document.getElementById(id):document.activeElement)?.getAttribute('aria-label')
      })
      if(label===messages['history.openSession'])return
    }
    assert.fail('Tab must reach Open in session')
  }
  for(const label of [messages['messageSection.search.closeAriaLabel'],messages['history.technical'],scopeLabel]){
    await page.keyboard.press('Shift+Tab')
    await focusLabel(label)
  }
  for(const label of [messages['history.technical'],messages['messageSection.search.closeAriaLabel'],messages['messageSection.search.ariaLabel']]){
    await page.keyboard.press('Tab')
    await focusLabel(label)
  }
  const read=(route)=>page.waitForResponse(response=>response.url().endsWith(`/session-history/${route}`)
    && (route==='window'||response.request().postDataJSON()?.query==='Existing'))
  const [literal]=await Promise.all([read('query'),input.fill('Existing')])
  assert(literal.ok(),`Literal broker status ${literal.status()}`)
  const hitName=(kind,text)=>`${messages['history.'+kind]} ${text}`
  const answer=hitName('text','Existing answer')
  await search.getByRole('button',{name:answer,exact:true}).waitFor()
  const title=search.getByRole('button',{name:messages['messageSection.search.closeAriaLabel'],exact:true})
  const start=await title.boundingBox()
  assert(start)
  // The draggable spacer ends at the close button.
  const x=start.x-20,y=start.y+start.height/2
  const height=page.viewportSize().height
  const shiftX=40
  const distance=touch?28:height-20-y
  if(touch){
    const event=(type,dx,dy)=>cdp.send('Input.dispatchTouchEvent',{
      type,touchPoints:type==='touchEnd'?[]:[{x:x+dx,y:y+dy}],
    })
    await event('touchStart',0,0)
    await event('touchMove',10,14)
    await event('touchMove',shiftX,distance)
    assert(await input.evaluate(el=>el===document.activeElement),'Dragging must keep the real search input focused')
    await event('touchEnd')
  }else{
    // Move the window away from the transcript area sampled for active-match ink.
    await page.mouse.move(x,y)
    await page.mouse.down()
    await page.mouse.move(x+shiftX,y+distance,{steps:5})
    assert(await input.evaluate(el=>el===document.activeElement),'Dragging must keep the real search input focused')
    await page.mouse.up()
  }
  // The desktop drag clamps at the bottom. Its final X distinguishes the last step in the mirror.
  await title.evaluate((element,{targetX,minY})=>new Promise((resolve,reject)=>{
    const until=performance.now()+3000
    const sample=now=>{
      const {left,top}=element.getBoundingClientRect()
      if(top>minY&&(targetX===null||Math.abs(left-targetX)<1))resolve()
      else if(now>=until)reject(Error('Dragging the toolbar must move the search window'))
      else requestAnimationFrame(sample)
    }
    requestAnimationFrame(sample)
  }),{targetX:touch?null:start.x+shiftX,minY:start.y+(touch?10:80)})
  assert(await input.evaluate(el=>el===document.activeElement),'Releasing the toolbar must keep the query editable')
  let windows=0
  let excerpts=0
  const count=request=>{
    if(request.url().endsWith('/session-history/window'))windows++
    if(request.url().endsWith('/session/ses_another/message/message-00000'))excerpts++
  }
  page.on('request',count)
  try{
    await press(search,answer)
    assert.equal(windows,0,'A resident result needs no window')
    // Fit all four technical hits before tapping their actual centers.
    if(touch)await resize({width:844,height:540})
    const technical=search.getByRole('checkbox',{name:messages['history.technical'],exact:true})
    const [results]=await Promise.all([read('query'),activate(technical)])
    assert(results.ok()&&results.request().postDataJSON().includeTechnical)
    await search.getByRole('checkbox',{name:messages['history.technical'],exact:true,checked:true}).waitFor()
    const rail=page.getByRole('navigation',{name:messages['messageTimeline.ariaLabel']})
    const grep=rail.getByRole('button',{name:'grep',exact:true}).first()
    const toolHit=hitName('tool','Existing technical tool match')
    const reasoningHit=hitName('reasoning','Existing reasoning match')
    const argumentsHit=hitName('tool','Existing arguments only')
    await Promise.all([answer,toolHit,reasoningHit,argumentsHit].map(name=>
      search.getByRole('button',{name,exact:true}).waitFor()))
    // On the resized phone the resident match centers after its row is mounted.
    const conversation=page.getByRole('region',{name:messages['settings.voice.conversation.title'],exact:true})
    const answerTop=(center=false)=>conversation.evaluate((region,center)=>new Promise((resolve,reject)=>{
      const until=performance.now()+3000
      const sample=now=>{
        const view=region.getBoundingClientRect()
        const row=[...region.querySelectorAll('p')].find(p=>p.textContent==='Existing answer')?.getBoundingClientRect()
        if(row?.height&&row.top>=view.top&&row.bottom<=view.bottom){
          const top=row.top-view.top
          if(!center||Math.abs(top+row.height/2-view.height/2)<1)return resolve(top)
        }
        if(now>=until)return reject(Error('Existing answer did not reach its reading position'))
        requestAnimationFrame(sample)
      }
      requestAnimationFrame(sample)
    }),center)
    const toolBody=page.getByText('Found Existing technical tool match',{exact:true}).and(page.locator('p, pre, code'))
    const filtered=search.getByText(messages['history.destinationFiltered'],{exact:true})
    const alert=page.getByRole('alert').filter({hasText:messages['history.destinationFiltered']})
    const source=page.getByRole('heading',{name:'Existing history',exact:true})
    const rejected=async()=>{
      await alert.waitFor()
      await source.waitFor()
      assert.equal(await page.getByRole('heading',{name:'Another session',exact:true}).count(),0)
    }
    const setTool=async(mode,expectedTop)=>{
      const before=windows
      const [refresh,response]=await Promise.all([
        page.waitForResponse(r=>r.url().endsWith('/session-history/window')&&r.request().postDataJSON().sessionID==='ses_existing'),
        attestedPatch('/api/storage/config/ui',{settings:{toolCallExpansionDefaults:{tools:{grep:mode}}}}),
      ])
      assert(response.ok,`History search config PATCH failed with status ${response.status}`)
      const target=refresh.request().postDataJSON().target
      assert.equal(target.kind,'around')
      assert.match(target.messageID,/^message-0000[0-2]$/)
      assert.equal((await refresh.json()).status,'window')
      await grep.waitFor({state:mode==='hidden'?'detached':'visible'})
      // The rail reflects the filter immediately; Fork requires an installed reader window.
      await page.getByRole('button',{name:messages['messageItem.actions.forkTitle'],exact:true,disabled:false}).first().waitFor()
      if(expectedTop!==undefined){
        const top=await answerTop()
        assert(Math.abs(top-expectedTop)<1,`Setting grep to ${mode} moved the answer from ${expectedTop} to ${top}`)
      }
      assert.equal(windows,before+1,'Changing visibility rereads only the source bookmark')
    }
    await grep.waitFor()
    const bookmark=await answerTop(touch)
    assert.equal(windows,0,'Rendering technical results must keep the resident window')
    await setTool('hidden',bookmark)
    const hidden=windows
    await press(search,toolHit)
    await filtered.waitFor()
    assert.equal(await toolBody.count(),0,'A filtered search hit must not reveal a tool')
    assert.equal(windows,hidden,'A refused resident jump must keep its window')
    await setTool('collapsed',bookmark)
    const shown=windows
    assert.equal(await toolBody.count(),0,'Showing the tool must leave its group collapsed')
    await installPngReader(page)
    const activeInk=async box=>{
      await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))))
      return page.evaluate(async png=>{
        const [{pixels}]=await globalThis.__codenomadReadPngs([`data:image/png;base64,${png}`])
        for(let i=0;i<pixels.length;i+=4){
          if(pixels[i]===250&&pixels[i+1]===204&&pixels[i+2]===21)return true
        }
        return false
      },(await page.screenshot(box?{clip:box}:{})).toString('base64'))
    }
    for(const [hit,body] of [
      [toolHit,'Found Existing technical tool match'],
      [reasoningHit,'Existing reasoning match in the opened card'],
    ]){
      await press(search,hit)
      await filtered.waitFor({state:'detached'})
      await page.getByText(body,{exact:true}).and(page.locator('p, pre, code')).first().waitFor()
      if(touch)continue
      assert(await activeInk(),`The active occurrence is painted for ${hit}`)
    }
    assert.equal(windows,shown,'Revealing technical matches must also stay local')
    await press(search,argumentsHit)
    await rejected()
    assert.equal(windows,shown,'Arguments-only refusal must also stay local')
    await alert.evaluate(el=>new Promise((resolve,reject)=>{
      const until=performance.now()+3000
      const step=now=>{
        const r=el.getBoundingClientRect()
        if(r.width>0&&r.height>0)return resolve()
        if(now>=until)return reject(Error('Alert did not gain layout'))
        requestAnimationFrame(step)
      }
      requestAnimationFrame(step)
    }))
    const picker=search.getByRole('combobox',{name:scopeLabel,exact:true})
    await picker.waitFor()
    await picker.evaluate(el=>new Promise((resolve,reject)=>{
      const until=performance.now()+3000
      let prev=null,stableSince=0,frames=0
      const step=now=>{
        const r=el.getBoundingClientRect()
        const same=prev&&Math.abs(r.left-prev.left)<0.5&&Math.abs(r.top-prev.top)<0.5&&Math.abs(r.width-prev.width)<0.5&&Math.abs(r.height-prev.height)<0.5
        if(r.width>0&&r.height>0&&same){
          frames++
          if(frames>=2&&now-stableSince>=120)return resolve()
        }else{
          prev={left:r.left,top:r.top,width:r.width,height:r.height}
          stableSince=now
          frames=0
        }
        if(now>=until)return reject(Error('Select trigger did not settle'))
        requestAnimationFrame(step)
      }
      requestAnimationFrame(step)
    }))
    await activate(picker)
    await page.getByRole('listbox').waitFor()
    const workspace=page.getByRole('option',{name:messages['history.workspace'],exact:true})
    const [ranked]=await Promise.all([read('ranked'),activate(workspace)])
    if(!ranked.ok())assert.fail(`Ranked broker status ${ranked.status()}: ${await ranked.text()}`)
    const destinationName=hitName('text','Existing ranked destination')
    const remoteTool=hitName('tool','Existing remote tool match')
    const first=search.getByRole('button',{name:destinationName,exact:true})
    await search.locator('[aria-description="Another session · history-linked"]').and(first).waitFor()
    const rankedNames=await search.getByRole('button').filter({hasText:/Existing /}).allTextContents()
    assert.deepEqual(rankedNames.slice(0,2).sort(),[answer,destinationName].sort())
    assert.equal(rankedNames[2],remoteTool)
    if(!touch){
      const remotePreview=page.waitForResponse(response=>response.url().endsWith('/session/ses_another/message/message-00001'))
      await press(search,remoteTool)
      assert((await remotePreview).ok())
      const release=holdNextAnchor()
      try{
        const proposed=page.waitForRequest(request=>request.url().endsWith('/session-history/window')
          && request.postDataJSON()?.target?.messageID==='message-00001')
        await focusOpen()
        await page.keyboard.press('Enter')
        assert.equal((await proposed).postDataJSON().sessionID,'ses_another')
        await setTool('hidden')
      }finally{release()}
      await rejected()
      await search.getByRole('group',{name:'Another session',exact:true}).waitFor()
      assert.equal(windows,shown+2,'Only the destination preflight and the visibility refresh may read windows on refusal')
      await setTool('collapsed')
    }
    const beforeOpen=shown+(touch?0:3)
    assert.equal(windows,beforeOpen)
    if(touch){
      const more=search.getByRole('button',{name:messages['history.furtherBack'],exact:true})
      const model=page.getByRole('button',{name:messages['modelSelector.trigger.primary'].replace('{model}',messages['modelSelector.none']),exact:true})
      const worktree=page.getByRole('combobox',{name:messages['sessionList.worktree.tooltip'].replace('{worktree}',messages['sessionList.worktree.workspace']),exact:true})
      let current=ranked
      for(const [height,x] of [[320,352],[320,160],[245,352]]){
        await resize({width:844,height})
        const short=await search.boundingBox(), toolbar=await title.boundingBox()
        assert(short&&toolbar&&short.y>=0&&short.height<height)
        const bottom=short.y+short.height
        const y=height-26
        assert(y<bottom&&bottom<=height&&x>short.x&&x<short.x+short.width)
        if(height===320){
          const underneath=await (x===352?model:worktree).boundingBox()
          assert(underneath&&x>=underneath.x&&x<underneath.x+underneath.width&&y>=underneath.y&&y<underneath.y+underneath.height,
            `Swipe at ${x},${y} must cover a live composer selector`)
        }
        const start=await more.boundingBox(), hit=await first.boundingBox()
        assert(start&&hit&&start.y+start.height>bottom,'The continuation starts below the short window')
        const swipe=y=>cdp.send('Input.synthesizeScrollGesture',{
          x,y,yDistance:-160,gestureSourceType:'touch',speed:800,preventFling:true,
        })
        await swipe(y)
        // A gesture starting inside the nested list moves the hits first.
        await first.evaluate((el,top)=>new Promise((resolve,reject)=>{
          const end=performance.now()+3000
          const moved=()=>{
            if(el.getBoundingClientRect().top<top-1)return resolve()
            if(performance.now()>end)return reject(Error('Swipe did not scroll the search results'))
            requestAnimationFrame(moved)
          }
          moved()
        }),hit.y)
        const assertClosed=async()=>{
          assert.equal(await page.getByRole('listbox').count(),0,`Swipe at ${x},${y} opened a selector`)
          assert.equal(await page.locator('[aria-expanded="true"]').and(model.or(worktree)).count(),0)
          assert.equal(await page.getByText(messages['instanceShell.worktree.create'],{exact:true}).count(),0)
        }
        if(height===320){
          await assertClosed()
          await swipe(bottom-54)
        }
        // Wait for elastic overscroll to settle before the single tap.
        await more.evaluate((element,bottom)=>new Promise((resolve,reject)=>{
          let previous,stable=0,stableSince=0
          const deadline=performance.now()+3000
          const sample=now=>{
            const {x,y,width,height}=element.getBoundingClientRect()
            const rect=[x,y,width,height].join()
            if(width>0&&height>0&&y+height<=bottom&&rect===previous){
              if(++stable>=4&&now-stableSince>=200)return resolve()
            }else{
              previous=rect
              stable=0
              stableSince=now
            }
            if(now>=deadline)reject(Error('Continuation never settled after the swipe'))
            else requestAnimationFrame(sample)
          }
          requestAnimationFrame(sample)
        }),bottom)
        const end=await more.boundingBox()
        assert(end&&end.y>=toolbar.y+toolbar.height&&end.y+end.height<=bottom,'Scrolling the body reveals the continuation')
        assert.deepEqual(await title.boundingBox(),toolbar,'The toolbar stays fixed while the body scrolls')
        await assertClosed()
        const [older]=await Promise.all([read('ranked'),activate(more)])
        assert(older.ok())
        assert.equal(older.request().postDataJSON().cursor,(await current.json()).cursor)
        await search.getByRole('button',{name:hitName('text','Existing older result'),exact:true}).waitFor()
        await resize(landscape)
        await page.keyboard.press('Control+f')
        await input.fill('Ex')
        const [restarted]=await Promise.all([read('ranked'),input.fill('Existing')])
        assert(restarted.ok())
        current=restarted
        await first.waitFor()
      }
      // The inter-session preview adds content; return to the original mobile viewport.
      await resize(viewport)
    }
    const releasePreview=holdNextPreview()
    const preview=page.waitForResponse(response=>response.url().endsWith('/session/ses_another/message/message-00000'))
    void preview.catch(()=>{})
    const details=search.getByRole('group',{name:'Another session',exact:true})
    try{
      await activate(first)
      await details.getByText(messages['messageSection.search.searching'],{exact:true}).waitFor()
      assert.equal(windows,beforeOpen,'Loading an excerpt must not page the transcript')
    }finally{
      releasePreview()
    }
    assert((await preview).ok())
    await details.getByText('history-linked',{exact:true}).waitFor()
    await details.getByText(messages['time.relative.hoursAgoShort'].replace('{count}','2'),{exact:true}).waitFor()
    await details.getByText(/Stored preview detail/).waitFor()
    assert.equal(windows,beforeOpen,'Preview must not read a transcript window')
    assert.equal(excerpts,1,'The preview reads the selected message once')
    await page.evaluate(()=>new Promise(resolve=>requestAnimationFrame(()=>requestAnimationFrame(resolve))))
    const open=search.getByRole('button',{name:messages['history.openSession'],exact:true})
    if(touch){
      const bounds=await search.boundingBox(), box=await open.boundingBox()
      assert(bounds&&box&&box.y>=bounds.y&&box.y+box.height<=bounds.y+bounds.height,
        'The open action must be inside the search window before the tap')
    }
    if(!touch){
      const placement='**/instance/api/session/ses_another'
      const release=Promise.withResolvers()
      let placements=0
      const observe=request=>{if(request.url().endsWith('/instance/api/session/ses_another'))placements++}
      page.on('request',observe)
      const box=await open.boundingBox()
      assert(box)
      const fail=async route=>{
        await release.promise
        await route.fulfill({status:503})
      }
      await page.route(placement,fail,{times:1})
      const placing=page.waitForRequest(request=>request.url().endsWith('/instance/api/session/ses_another'))
      const refused=page.waitForResponse(response=>response.url().endsWith('/instance/api/session/ses_another')&&response.status()===503)
      void refused.catch(()=>{})
      try{
        try{
          await Promise.all([placing,activate(open)])
          // The pinned Rune mirror does not expose Kit button disabled state.
          // Press the same physical point while the real request remains pending.
          await page.mouse.click(box.x+box.width/2,box.y+box.height/2)
        }finally{
          release.resolve()
        }
        await refused
        await details.getByText(messages['history.openFailed'],{exact:true}).waitFor()
        assert.equal(placements,1,'Repeated Open must not bind the destination twice')
        assert.equal(windows,beforeOpen)
      }finally{
        page.off('request',observe)
      }
    }
    if(!touch)await focusOpen()
    const [destination]=await Promise.all([read('window'),touch?activate(open):page.keyboard.press('Enter')])
    const requested=destination.request().postDataJSON()
    assert.deepEqual(requested,{sessionID:'ses_another',target:{kind:'around',messageID:'message-00000'}})
    assert.equal(excerpts,1,'Opening reads the destination window, not a second excerpt')
    await page.getByRole('heading',{name:'Another session',exact:true}).waitFor()
    assert.equal(await search.count(),0,'The previous search belongs to its source view')
    const arrival=page.getByRole('paragraph').filter({hasText:'Existing ranked destination'})
    await arrival.waitFor()
    const box=await arrival.boundingBox()
    assert(box&&await activeInk(box),'The destination passage paints the active search highlight')
  }finally{
    page.off('request',count)
    if(touch)await resize(viewport)
  }
}
