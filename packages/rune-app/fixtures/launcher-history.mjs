import assert from 'node:assert/strict'

export function seedHistory({stores,webTimeline,webMobile,webAndroid,webSearch}) {
  const store=stores.get('ses_existing')
  if(webTimeline){
    store.append('assistant','Lead before the anchor').content.push(
      {type:'reasoning',text:'First fixture reasoning'},
      {type:'tool',id:'timeline-anchor',name:'read',state:{status:'completed',input:{file:'timeline.txt'},content:[{type:'text',text:'Tool output'}]}},
      {type:'text',text:'Exact position in the old message'},
      {type:'reasoning',text:'**Second fixture reasoning**'},
    )
    store.rows.push(
      {id:'timeline-compaction',type:'compaction',reason:'auto',status:'completed',summary:'Native compacted passage',time:{created:2,completed:3}},
      {id:'timeline-system',type:'system',text:'Native conversation context',time:{created:4}},
    )
    for(let i=0;i<220;i++)store.append('assistant',`Fixture passage ${i}`)
  }
  if(webMobile)for(let i=0;i<(webAndroid?70:210);i++)store.append('assistant',`Mobile history row ${i}`)
  // Give the answer room to center and break same-millisecond ranking ties with the prompt.
  const lead=webSearch&&store.append('assistant','Earlier passage')
  const prompt=store.append('user','Existing project history')
  if(lead){
    const now=prompt.time.created
    lead.time={created:now-2,completed:now-2}
    prompt.time={created:now-1,completed:now-1}
  }
  store.append('assistant','Existing answer')
  if(webSearch){
    const tool=store.append('assistant','Technical search fixture')
    tool.content.push(
      {type:'tool',id:'search-tool',name:'grep',state:{status:'completed',content:[{type:'text',text:'Found Existing technical tool match'}]}},
      {type:'tool',id:'neighbor',name:'read',state:{status:'completed',content:[{type:'text',text:'Other tool output'}]}},
    )
    const reasoning=store.append('assistant','Reasoning search fixture')
    reasoning.content.push({type:'reasoning',text:'Existing reasoning match in the opened card'})
    const args=store.append('assistant','Arguments fixture')
    args.content.push(
      {type:'tool',id:'search-input',name:'grep',state:{status:'completed',input:{extra:'Existing arguments only'},content:[{type:'text',text:'No match here'}]}},
    )
    const another=stores.get('ses_another')
    const hit=another.append('user','Existing ranked destination\n\nStored preview detail')
    hit.time.created-=2*60*60*1000
    const remote=another.append('assistant','Remote tool fixture')
    remote.content.push(
      {type:'tool',id:'remote-tool',name:'grep',state:{status:'completed',content:[{type:'text',text:'Existing remote tool match'}]}},
    )
  }
}

export function historyPreview(store,action){
  const row=store.rows.find(row=>row.id===action.split('/')[1])
  assert(row,'preview requests exactly one known history row')
  return {data:row}
}
