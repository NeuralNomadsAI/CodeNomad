import assert from 'node:assert/strict'

export function targetedReads(requests,id,project){
  const counts={}
  for(const stage of ['resume','verify']){
    const reads=requests.filter(r=>r.stage===stage&&r.lane==='rune-rust'&&r.method==='GET')
    const placements=reads.filter(r=>r.placement&&r.status===200&&r.path.endsWith(`/instance/api/session/${id}`))
    assert(placements.length,`${stage} must bind the saved session outside the first catalogue page`)
    const target=placements[0], catalogue=target.path.slice(0,-id.length-1)
    // Both tabs use the same directory. Only the restored occurrence's pre-bind pages matter.
    const before=reads.slice(0,reads.indexOf(target)).filter(r=>r.path===catalogue||r.path===`${catalogue}/`)
    assert(before.some(r=>r.status===200&&new URLSearchParams(r.query).get('directory')===project),
      `${stage} must load the first page of the saved project before binding`)
    assert(!before.some(r=>new URLSearchParams(r.query).has('cursor')),
      `${stage} must bind the saved session before paging its catalogue`)
    counts[stage]=placements.length
  }
  return counts
}
