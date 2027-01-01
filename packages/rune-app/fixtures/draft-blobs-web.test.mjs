import assert from 'node:assert/strict'
import test from 'node:test'
import {draftBlobs, indexedDbStore} from '../src/platform/storage/web_draft_blobs.js'

const DAY = 24 * 60 * 60 * 1000
const bytes = text => new TextEncoder().encode(text)

/** One browser profile: shared storage and locks, a clock, and tabs. */
function browser() {
    const blobs = new Map(), holders = new Map(), locked = new Set()
    let clock = 0, ids = 0, full = false
    const key = (holder, digest) => `${holder}/${digest}`
    const store = {
        get: async (holder, digest) => blobs.get(key(holder, digest))?.bytes,
        find: async digest => [...blobs.values()].find(row => row.digest === digest)?.bytes,
        digests: async holder => [...blobs.values()].filter(row => row.holder === holder).map(row => row.digest),
        put: async (holder, digest, bytes) => {
            if (full) throw new Error('QuotaExceededError')
            blobs.set(key(holder, digest), {holder, digest, bytes})
        },
        delete: async (holder, digest) => { blobs.delete(key(holder, digest)) },
        holders: async () => [...holders].map(([holder, seen]) => ({holder, seen})),
        touch: async (holder, seen) => { holders.set(holder, seen) },
        forget: async holder => {
            for (const [name, row] of blobs) if (row.holder === holder) blobs.delete(name)
            holders.delete(holder)
        },
    }
    const locks = {
        async request(name, _options, hold) {
            if (locked.has(name)) return hold(null)
            locked.add(name)
            return hold({name})
        },
        query: async () => ({held: [...locked].map(name => ({name}))}),
    }
    return {
        advance: time => { clock += time },
        quota: value => { full = value },
        stored: () => [...blobs.values()].map(row => `${row.holder}:${row.digest}`).sort(),
        /** A tab, or the reload of one when given its sessionStorage. */
        tab(session = new Map(), {withoutLocks = false} = {}) {
            const api = draftBlobs({
                store,
                locks: withoutLocks ? undefined : locks,
                session: {getItem: name => session.get(name) ?? null, setItem: (name, value) => { session.set(name, value) }},
                now: () => clock,
                newHolder: () => `tab${++ids}`,
            })
            const holder = () => session.get('codenomad.draft-blobs.holder')
            return {
                ...api,
                session,
                holder,
                close: () => { locked.delete(`codenomad.draft-blobs.${holder()}`) },
            }
        },
    }
}

const read = async (tab, digests) =>
    (await tab.read(digests)).map(([digest, content]) => [digest, new TextDecoder().decode(content)])

test('a reload restores exactly its bytes and two tabs stay apart', async () => {
    const page = browser()
    const first = page.tab(), second = page.tab()
    await first.write([['a', bytes('first')], ['b', bytes('shared')]])
    await second.write([['b', bytes('shared')], ['c', bytes('second')]])
    assert.deepEqual(await first.missing(['a', 'b', 'c']), ['c'])
    first.close()
    const reloaded = page.tab(first.session)
    assert.deepEqual(await read(reloaded, ['a', 'b']), [['a', 'first'], ['b', 'shared']])
    assert.equal(reloaded.holder(), 'tab1')
    assert.deepEqual(page.stored(), ['tab1:a', 'tab1:b', 'tab2:b', 'tab2:c'])
})

test('a removed or sent attachment never returns, and other tabs keep theirs', async () => {
    const page = browser()
    const first = page.tab(), second = page.tab()
    await first.write([['a', bytes('removed')], ['b', bytes('sent')]])
    await second.write([['a', bytes('removed')]])
    await first.retain(['b'])
    assert.deepEqual(page.stored(), ['tab1:b', 'tab2:a'])
    await first.clear()
    first.close()
    assert.deepEqual(page.stored(), ['tab2:a'])
    assert.deepEqual(await read(page.tab(first.session), ['b']), [])
})

test('operations run in call order, so a clear is not overtaken by a write', async () => {
    const page = browser()
    const tab = page.tab()
    await Promise.all([tab.write([['a', bytes('first')]]), tab.clear()])
    assert.deepEqual(page.stored(), [])
})

test('a duplicated tab takes its own holder and copies what it reads', async () => {
    const page = browser()
    const original = page.tab()
    await original.write([['a', bytes('copied')]])
    const duplicate = page.tab(new Map(original.session))
    assert.deepEqual(await read(duplicate, ['a']), [['a', 'copied']])
    assert.equal(duplicate.holder(), 'tab2')
    await original.retain([])
    assert.deepEqual(page.stored(), ['tab2:a'])
    await duplicate.retain([])
    assert.deepEqual(page.stored(), [])
})

test('without locks every load takes a new holder', async () => {
    const page = browser()
    const first = page.tab(new Map(), {withoutLocks: true})
    await first.write([['a', bytes('kept')]])
    const reloaded = page.tab(first.session, {withoutLocks: true})
    assert.deepEqual(await read(reloaded, ['a']), [['a', 'kept']])
    assert.equal(reloaded.holder(), 'tab2')
})

test('the sweep drops only tabs gone for more than seven days', async () => {
    const page = browser()
    const closed = page.tab(), idle = page.tab()
    await closed.write([['a', bytes('closed')]])
    await idle.write([['b', bytes('idle')]])
    closed.close()
    page.advance(6 * DAY)
    const recent = page.tab()
    await recent.write([['c', bytes('recent')]])
    recent.close()
    await page.tab().sweep()
    assert.deepEqual(page.stored(), ['tab1:a', 'tab2:b', 'tab3:c'])
    page.advance(2 * DAY)
    await page.tab().sweep()
    assert.deepEqual(page.stored(), ['tab2:b', 'tab3:c'])
    // Seen alive by the last sweep: the week starts there, not at its last save.
    idle.close()
    page.advance(6 * DAY)
    await page.tab().sweep()
    assert.deepEqual(page.stored(), ['tab2:b'])
    page.advance(2 * DAY)
    await page.tab().sweep()
    assert.deepEqual(page.stored(), [])
})

test('a full store rejects the write and later operations still run', async () => {
    const page = browser()
    const original = page.tab()
    await original.write([['a', bytes('kept')]])
    page.quota(true)
    await assert.rejects(original.write([['b', bytes('refused')]]), /QuotaExceededError/)
    // A duplicated tab still reads what it cannot copy.
    const duplicate = page.tab(new Map(original.session))
    assert.deepEqual(await read(duplicate, ['a']), [['a', 'kept']])
    assert.deepEqual(await duplicate.missing(['a']), ['a'])
    page.quota(false)
    await original.write([['b', bytes('accepted')]])
    assert.deepEqual(await read(original, ['a', 'b']), [['a', 'kept'], ['b', 'accepted']])
})

test('an unavailable or wedged IndexedDB costs one open timeout, not one per save', async () => {
    await assert.rejects(indexedDbStore(undefined).holders())
    let opens = 0, clock = 0
    const store = indexedDbStore({open: () => { opens++; return {} }}, undefined, 5, () => clock)
    const tab = draftBlobs({store, session: new Map(), newHolder: () => 'tab'})
    const save = () => assert.rejects(tab.write([['a', bytes('unsaved')]]), /did not open/)
    await save()
    await save()
    await assert.rejects(tab.missing(['a']), /did not open/)
    assert.equal(opens, 1)
    clock += 60_000
    await save()
    assert.equal(opens, 2)
})
