// Attachment bytes of Rune Web composer drafts. The snapshot in sessionStorage is
// authoritative: this only keeps the bytes it names, one set per tab ("holder"),
// so a tab never overwrites or deletes another's.
const DATABASE = 'codenomad.draft-blobs'
const HOLDER_KEY = 'codenomad.draft-blobs.holder'
// Not `codenomad.tabs.`: those locks are the live pages of the device tabs.
const LOCK = 'codenomad.draft-blobs.'
const STALE_MS = 7 * 24 * 60 * 60 * 1000
const REOPEN_MS = 60 * 1000

const randomHolder = () =>
    Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, '0')).join('')

/** `store` is the only IndexedDB-specific part; tests give it Maps. */
export function draftBlobs({store, session, locks, now = Date.now, newHolder = randomHolder}) {
    let claimed
    let tail = Promise.resolve()

    // Held until the document goes, reload included.
    const reserve = holder => locks
        ? new Promise(resolve => {
            locks.request(LOCK + holder, {ifAvailable: true}, lock => {
                resolve(lock !== null)
                if (lock !== null) return new Promise(() => {})
            }).catch(() => resolve(false))
        })
        : false

    // sessionStorage survives a reload, and a duplicated tab copies it: the lock decides.
    // Without locks the two look alike, so every load takes a new holder.
    async function claim() {
        let saved
        try { saved = session.getItem(HOLDER_KEY) } catch {}
        if (saved && await reserve(saved)) return saved
        const holder = newHolder()
        try { session.setItem(HOLDER_KEY, holder) } catch {}
        await reserve(holder)
        return holder
    }

    // One operation at a time, in call order: a retain or clear never overtakes a write.
    const queued = operation => {
        const result = tail.then(async () => {
            claimed ??= claim().catch(error => {
                claimed = undefined
                throw error
            })
            return operation(await claimed)
        })
        tail = result.catch(() => {})
        return result
    }

    const retain = digests => queued(async holder => {
        const keep = new Set(digests)
        for (const digest of await store.digests(holder)) {
            if (!keep.has(digest)) await store.delete(holder, digest)
        }
        await store.touch(holder, now())
    })

    return {
        retain,
        clear: () => retain([]),
        read: digests => queued(async holder => {
            const found = []
            for (const digest of digests) {
                let bytes = await store.get(holder, digest)
                if (!bytes) {
                    // A duplicated tab copies what it reads; the next save retries a refused copy.
                    bytes = await store.find(digest)
                    if (bytes) await store.put(holder, digest, bytes).catch(() => {})
                }
                if (bytes) found.push([digest, bytes])
            }
            // Last, so an unavailable database costs one open timeout at startup.
            await store.touch(holder, now()).catch(() => {})
            return found
        }),
        // Saves only send the bytes this tab does not hold yet.
        missing: digests => queued(async holder => {
            const held = new Set(await store.digests(holder))
            return digests.filter(digest => !held.has(digest))
        }),
        write: entries => queued(async holder => {
            await store.touch(holder, now())
            for (const [digest, bytes] of entries) await store.put(holder, digest, bytes)
        }),
        // Drops closed tabs. Never on pagehide, which a reload fires too.
        sweep: () => queued(async own => {
            const live = new Set(locks ? (await locks.query()).held.map(lock => lock.name) : [])
            for (const {holder, seen} of await store.holders()) {
                if (holder === own) continue
                // The week starts when a tab was last seen alive, not when it last saved.
                if (live.has(LOCK + holder)) await store.touch(holder, now())
                else if (now() - seen > STALE_MS) await store.forget(holder)
            }
        }),
    }
}

export function indexedDbStore(factory, keyRange, openTimeout = 5000, now = Date.now) {
    let opening
    let failedAt = Infinity
    // A failed open stays failed for a while: a wedged database must not cost
    // every save a new timeout.
    const open = () => {
        if (now() - failedAt >= REOPEN_MS) {
            opening = undefined
            failedAt = Infinity
        }
        return opening ??= connect().catch(error => {
            failedAt = now()
            throw error
        })
    }
    const connect = () => new Promise((resolve, reject) => {
        const request = factory.open(DATABASE, 1)
        // A blocked or wedged open must not hold up startup.
        let expired = false
        const timer = setTimeout(() => {
            expired = true
            reject(new Error('IndexedDB did not open'))
        }, openTimeout)
        request.onupgradeneeded = () => {
            const blobs = request.result.createObjectStore('blobs', {keyPath: ['holder', 'digest']})
            blobs.createIndex('digest', 'digest')
            request.result.createObjectStore('holders', {keyPath: 'holder'})
        }
        request.onerror = () => {
            clearTimeout(timer)
            reject(request.error)
        }
        request.onsuccess = () => {
            clearTimeout(timer)
            const database = request.result
            if (expired) return database.close()
            database.onversionchange = database.onclose = () => {
                database.close()
                opening = undefined
            }
            resolve(database)
        }
    })

    const run = async (name, mode, operation) => {
        const database = await open()
        return new Promise((resolve, reject) => {
            const transaction = database.transaction(name, mode)
            const request = operation(transaction.objectStore(name))
            transaction.oncomplete = () => resolve(request.result)
            // A refused write (quota) aborts the transaction.
            transaction.onabort = () => reject(transaction.error ?? new Error('IndexedDB transaction aborted'))
        })
    }
    const read = (name, operation) => run(name, 'readonly', operation)
    const write = (name, operation) => run(name, 'readwrite', operation)
    const held = holder => keyRange.bound([holder], [holder, []])

    return {
        get: async (holder, digest) => (await read('blobs', blobs => blobs.get([holder, digest])))?.bytes,
        find: async digest => (await read('blobs', blobs => blobs.index('digest').get(digest)))?.bytes,
        digests: async holder => (await read('blobs', blobs => blobs.getAllKeys(held(holder)))).map(key => key[1]),
        put: (holder, digest, bytes) => write('blobs', blobs => blobs.put({holder, digest, bytes})),
        delete: (holder, digest) => write('blobs', blobs => blobs.delete([holder, digest])),
        holders: () => read('holders', holders => holders.getAll()),
        touch: (holder, seen) => write('holders', holders => holders.put({holder, seen})),
        forget: async holder => {
            await write('blobs', blobs => blobs.delete(held(holder)))
            await write('holders', holders => holders.delete(holder))
        },
    }
}

let page
const blobs = () => page ??= draftBlobs({
    store: indexedDbStore(globalThis.indexedDB, globalThis.IDBKeyRange),
    session: globalThis.sessionStorage,
    locks: globalThis.navigator.locks,
})

export const readDraftBlobs = digests => blobs().read(digests)
export const missingDraftBlobs = digests => blobs().missing(digests)
export const writeDraftBlobs = entries => blobs().write(entries)
// Rust does not await these: they queue at call time, and a failed cleanup only
// leaves bytes that no snapshot names.
export const retainDraftBlobs = digests => { blobs().retain(digests).catch(() => {}) }
export const clearDraftBlobs = () => { blobs().clear().catch(() => {}) }
export const sweepDraftBlobs = () => { blobs().sweep().catch(() => {}) }
