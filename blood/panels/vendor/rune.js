// From https://github.com/anomalyco/rune (crates/rune-psychoscript/src/prelude.js), MIT License, Copyright (c) 2026 Anomaly.
// Changed here: a reported error carries its message before its stack, which QuickJS leaves out.
return {
  __rune_prelude_init(host) {
  const PromiseCtor = Promise;
  const ErrorCtor = Error;
  const TypeErrorCtor = TypeError;
  const NumberCtor = Number;
  const StringCtor = String;
  const isFiniteNum = Number.isFinite;
  const createObj = Object.create;
  const defineProp = Object.defineProperty;
  const getOwnPropDesc = Object.getOwnPropertyDescriptor;
  const objKeys = Object.keys;
  const objFreeze = Object.freeze;
  const isArray = Array.isArray;
  // Disjoint ID namespace from host `Sched` task IDs (which start at 1) so
  // `task.cancel(setTimeout(...))` can never cancel an unrelated `task.*` handle.
  const TIMER_ID_BASE = 0x40000000;
  const MAX_TIMER_MS = 2147483647;
  const call = Function.prototype.call;
  const bind = Function.prototype.bind;
  const fnCall = bind.call(call, Function.prototype.call);
  const fnApply = bind.call(call, Function.prototype.apply);
  const arrIndexOf = bind.call(call, Array.prototype.indexOf);
  const arrSplice = bind.call(call, Array.prototype.splice);
  const arrPush = bind.call(call, Array.prototype.push);
  const arrSlice = bind.call(call, Array.prototype.slice);
  const promiseThen = bind.call(call, PromiseCtor.prototype.then);
  const resolvedPromise = PromiseCtor.resolve();

  function reportTaskError(err) {
    let msg = err;
    try {
      if (err && typeof err === "object") {
        const stack = err.stack;
        if (typeof stack === "string" && stack.length > 0) {
          msg = err.name + ": " + err.message + "\n" + stack;
        } else {
          const message = err.message;
          if (typeof message === "string") {
            const name = err.name;
            msg = name ? (name + ": " + message) : message;
          }
        }
      }
    } catch (_) {
      // Hostile getter on thrown error object: fall back to host-side formatting.
    }
    host(4, msg);
  }

  function runCatching(fn, args) {
    try {
      const res = fnApply(fn, undefined, args);
      if (res && typeof res === "object" && typeof res.then === "function") {
        res.then(undefined, reportTaskError);
      }
      return res;
    } catch (err) {
      reportTaskError(err);
      return undefined;
    }
  }

  let activeSpawn = null;

  function removeItem(list, item) {
    const idx = arrIndexOf(list, item);
    if (idx >= 0) arrSplice(list, idx, 1);
  }

  // Propagates `owner` across `await` boundaries via ECMA-262 FIFO microtask ordering:
  // the microtask queued before `settle(val)` restores `activeSpawn = owner` for the resumed
  // `async` body, and the one queued after resets it to `null`.
  function settleForOwner(owner, settle, val) {
    if (owner) {
      if (owner.cancelled) return;
      promiseThen(resolvedPromise, function() { activeSpawn = owner; });
      settle(val);
      promiseThen(resolvedPromise, function() { activeSpawn = null; });
    } else {
      settle(val);
    }
  }

  function makeTaskHandle(id, state) {
    return {
      __id: id,
      cancel() {
        if (state.cancelled) return;
        state.cancelled = true;
        if (id > 0) host(3, id);
        for (let i = 0; i < state.pending.length; i++) {
          host(3, state.pending[i]);
        }
        state.pending.length = 0;
        for (let i = 0; i < state.waiters.length; i++) {
          state.waiters[i].remove();
        }
        state.waiters.length = 0;
      },
      get cancelled() {
        return state.cancelled;
      },
    };
  }

  function scheduleChild(fn, args, register) {
    const state = { cancelled: false, pending: [], waiters: [] };
    const parent = activeSpawn;
    let id = 0;
    id = register(function() {
      if (parent) removeItem(parent.pending, id);
      if (state.cancelled || (parent && parent.cancelled)) return;
      const prev = activeSpawn;
      activeSpawn = state;
      try {
        runCatching(fn, args);
      } finally {
        activeSpawn = prev;
      }
    });
    if (parent) {
      if (parent.cancelled) {
        host(3, id);
      } else {
        arrPush(parent.pending, id);
      }
    }
    return makeTaskHandle(id, state);
  }

  // ---- Timers (defined before AbortSignal so AbortSignal.timeout can use setTimeoutFn) ----

  let nextTimerId = TIMER_ID_BASE;
  const activeTimers = createObj(null);

  function toDelaySeconds(ms) {
    const n = ms === undefined ? 0 : +ms;
    return n > 0 && n <= MAX_TIMER_MS ? n / 1000 : 0;
  }

  function setTimeoutFn(fn, ms, ...args) {
    if (typeof fn !== "function") {
      throw new TypeErrorCtor("setTimeout needs a function");
    }
    const delaySec = toDelaySeconds(ms);
    const timerId = nextTimerId++;
    const entry = { hostId: 0, cancelled: false };
    const hid = host(1, delaySec, function() {
      delete activeTimers[timerId];
      if (entry.cancelled) return;
      runCatching(fn, args);
    });
    if (hid > 0) {
      entry.hostId = hid;
      activeTimers[timerId] = entry;
    }
    return timerId;
  }

  function setIntervalFn(fn, ms, ...args) {
    if (typeof fn !== "function") {
      throw new TypeErrorCtor("setInterval needs a function");
    }
    const delaySec = toDelaySeconds(ms);
    const timerId = nextTimerId++;
    const entry = { hostId: 0, cancelled: false };
    function tick() {
      entry.hostId = 0;
      if (entry.cancelled) {
        delete activeTimers[timerId];
        return;
      }
      try {
        runCatching(fn, args);
      } finally {
        if (!entry.cancelled) {
          const hid = host(1, delaySec, tick);
          if (hid > 0) {
            entry.hostId = hid;
          } else {
            entry.cancelled = true;
            delete activeTimers[timerId];
          }
        } else {
          delete activeTimers[timerId];
        }
      }
    }
    const hid = host(1, delaySec, tick);
    if (hid > 0) {
      entry.hostId = hid;
      activeTimers[timerId] = entry;
    }
    return timerId;
  }

  function clearTimerFn(id) {
    let n;
    try {
      n = typeof id === "number" ? id : NumberCtor(id);
    } catch (_) {
      return;
    }
    if (!(n >= TIMER_ID_BASE)) return;
    const entry = activeTimers[n];
    if (!entry) return;
    entry.cancelled = true;
    delete activeTimers[n];
    if (entry.hostId > 0) {
      const hid = entry.hostId;
      entry.hostId = 0;
      host(3, hid);
    }
  }

  // ---- Standard AbortController / AbortSignal ---------------------------------------------

  function makeNamedError(name, message) {
    const err = new ErrorCtor(message);
    err.name = name;
    return err;
  }

  const ABORT_TOKEN = {};

  class AbortSignalCtor {
    constructor(token) {
      if (token !== ABORT_TOKEN) {
        throw new TypeErrorCtor("Illegal constructor");
      }
    }

    static abort(reason) {
      const pair = createAbortPair();
      pair.trigger(reason);
      return pair.signal;
    }

    static timeout(ms) {
      const n = NumberCtor(ms);
      if (!isFiniteNum(n) || n < 0) {
        throw new TypeErrorCtor("AbortSignal.timeout requires a non-negative finite number of milliseconds");
      }
      const pair = createAbortPair();
      // Schedule directly on the host delay op (in seconds) rather than setTimeout so large timeouts
      // (> 2^31-1 ms) are not clamped to 0 ms.
      host(1, n / 1000, function() {
        pair.trigger(makeNamedError("TimeoutError", "The operation timed out."));
      });
      return pair.signal;
    }

    static any(signals) {
      if (signals === null || signals === undefined || typeof signals !== "object") {
        throw new TypeErrorCtor("AbortSignal.any requires an iterable of AbortSignals");
      }
      const unique = [];
      let alreadyAborted = null;
      function accept(s) {
        if (!(s instanceof AbortSignalCtor)) {
          throw new TypeErrorCtor("AbortSignal.any requires AbortSignal elements");
        }
        if (alreadyAborted === null && s.aborted) {
          alreadyAborted = s;
        }
        if (arrIndexOf(unique, s) < 0) {
          arrPush(unique, s);
        }
      }
      if (isArray(signals)) {
        for (let i = 0; i < signals.length; i++) {
          accept(signals[i]);
        }
      } else {
        for (const s of signals) {
          accept(s);
        }
      }
      const pair = createAbortPair();
      if (alreadyAborted !== null) {
        pair.trigger(alreadyAborted.reason);
        return pair.signal;
      }
      const cleanups = [];
      function detachAll() {
        for (let i = 0; i < cleanups.length; i++) {
          const c = cleanups[i];
          c.sig.removeEventListener("abort", c.fn);
        }
        cleanups.length = 0;
      }
      for (let i = 0; i < unique.length; i++) {
        const s = unique[i];
        const fn = function() {
          detachAll();
          pair.trigger(s.reason);
        };
        arrPush(cleanups, { sig: s, fn });
        s.addEventListener("abort", fn, { once: true });
      }
      return pair.signal;
    }
  }

  function createAbortPair() {
    let aborted = false;
    let reason = undefined;
    let onabort = null;
    const listeners = [];

    const signal = new AbortSignalCtor(ABORT_TOKEN);

    function findListener(fn) {
      for (let i = 0; i < listeners.length; i++) {
        if (listeners[i].fn === fn) return i;
      }
      return -1;
    }

    function trigger(r) {
      if (aborted) return;
      aborted = true;
      reason = r !== undefined ? r : makeNamedError("AbortError", "The operation was aborted.");
      const event = { type: "abort", target: signal, currentTarget: signal };
      const snap = listeners.length > 0 ? arrSlice(listeners) : null;
      if (typeof onabort === "function") {
        try {
          fnCall(onabort, signal, event);
        } catch (err) {
          reportTaskError(err);
        }
      }
      listeners.length = 0;
      if (snap !== null) {
        for (let i = 0; i < snap.length; i++) {
          const entry = snap[i];
          if (entry.removed) continue;
          entry.removed = true;
          try {
            if (typeof entry.fn === "function") {
              fnCall(entry.fn, signal, event);
            } else if (entry.fn && typeof entry.fn.handleEvent === "function") {
              fnCall(entry.fn.handleEvent, entry.fn, event);
            }
          } catch (err) {
            reportTaskError(err);
          }
        }
      }
    }

    defineProp(signal, "aborted", {
      enumerable: true,
      configurable: true,
      get() { return aborted; },
    });
    defineProp(signal, "reason", {
      enumerable: true,
      configurable: true,
      get() { return reason; },
    });
    defineProp(signal, "onabort", {
      enumerable: true,
      configurable: true,
      get() { return onabort; },
      set(fn) { onabort = typeof fn === "function" ? fn : null; },
    });
    signal.addEventListener = function(type, fn, opts) {
      if (aborted || type !== "abort") return;
      if (typeof fn !== "function" && !(fn && typeof fn === "object" && typeof fn.handleEvent === "function")) {
        return;
      }
      if (findListener(fn) >= 0) return;
      const once = !!(opts && typeof opts === "object" && opts.once);
      const entry = { fn, once, removed: false };
      arrPush(listeners, entry);
    };
    signal.removeEventListener = function(type, fn) {
      if (type !== "abort") return;
      const idx = findListener(fn);
      if (idx >= 0) {
        listeners[idx].removed = true;
        arrSplice(listeners, idx, 1);
      }
    };
    signal.throwIfAborted = function() {
      if (aborted) throw reason;
    };

    return { signal, trigger };
  }

  class AbortControllerCtor {
    constructor() {
      const pair = createAbortPair();
      defineProp(this, "signal", {
        enumerable: true,
        configurable: true,
        get() { return pair.signal; },
      });
      this.abort = function(reason) {
        pair.trigger(reason);
      };
    }
  }

  // Per-VM disposal controller aborted by the host on hot reload or VM teardown.
  const disposePair = createAbortPair();

  const task = {
    get signal() {
      return disposePair.signal;
    },
    spawn(fn, ...args) {
      if (typeof fn !== "function") {
        throw new TypeErrorCtor("task.spawn needs a function");
      }
      const state = { cancelled: false, pending: [], waiters: [] };
      const prev = activeSpawn;
      activeSpawn = state;
      let res;
      try {
        res = runCatching(fn, args);
      } finally {
        activeSpawn = prev;
      }
      if (res && typeof res === "object" && typeof res.then === "function") {
        const finish = function() {
          state.pending.length = 0;
          state.waiters.length = 0;
        };
        res.then(finish, finish);
      }
      return makeTaskHandle(0, state);
    },
    defer(fn, ...args) {
      if (typeof fn !== "function") {
        throw new TypeErrorCtor("task.defer needs a function");
      }
      return scheduleChild(fn, args, function(cb) { return host(0, cb); });
    },
    delay(seconds, fn, ...args) {
      if (typeof fn !== "function") {
        throw new TypeErrorCtor("task.delay needs a function");
      }
      const s = typeof seconds === "number" && seconds > 0 ? seconds : 0;
      return scheduleChild(fn, args, function(cb) { return host(1, s, cb); });
    },
    wait(seconds) {
      const s = typeof seconds === "number" && seconds > 0 ? seconds : 0;
      const owner = activeSpawn;
      return new PromiseCtor(function(resolve) {
        if (owner && owner.cancelled) return;
        let id = 0;
        id = host(2, s, function(elapsed) {
          if (owner) {
            removeItem(owner.pending, id);
            if (owner.cancelled) return;
          }
          settleForOwner(owner, resolve, elapsed);
        });
        if (owner) {
          if (owner.cancelled) {
            host(3, id);
          } else {
            arrPush(owner.pending, id);
          }
        }
      });
    },
    cancel(handle) {
      if (handle && typeof handle === "object") {
        if (typeof handle.cancel === "function") {
          handle.cancel();
        } else if (typeof handle.__id === "number" && handle.__id > 0 && handle.__id < TIMER_ID_BASE) {
          host(3, handle.__id);
        }
      } else if (typeof handle === "number" && handle > 0 && handle < TIMER_ID_BASE) {
        host(3, handle);
      }
    },
  };

  function makeSignal(withFire) {
    let list = [];
    let waiting = [];
    let version = 0;

    function addConn(fn, once) {
      if (typeof fn !== "function") {
        throw new TypeErrorCtor("Connect and Once need a function");
      }
      let connected = true;
      const entry = { fn, once, isConnected: () => connected, disconnect: null };
      const conn = {
        get Connected() { return connected; },
        Disconnect() {
          if (!connected) return;
          connected = false;
          removeItem(list, entry);
        },
      };
      entry.disconnect = conn.Disconnect;
      arrPush(list, entry);
      return conn;
    }

    function fire(...args) {
      version += 1;
      if (list.length > 0) {
        const snap = arrSlice(list);
        for (let i = 0; i < snap.length; i++) {
          const e = snap[i];
          if (e.isConnected()) {
            if (e.once) e.disconnect();
            task.spawn(e.fn, ...args);
          }
        }
      }
      if (waiting.length > 0) {
        const w = waiting;
        waiting = [];
        const payload = args.length <= 1 ? args[0] : args;
        for (let i = 0; i < w.length; i++) {
          const waiter = w[i];
          if (waiter.owner) {
            removeItem(waiter.owner.waiters, waiter);
            if (waiter.owner.cancelled) continue;
          }
          settleForOwner(waiter.owner, waiter.resolve, payload);
        }
      }
    }

    const sig = {
      Connect(fn) { return addConn(fn, false); },
      Once(fn) { return addConn(fn, true); },
      Wait() {
        const owner = activeSpawn;
        return new PromiseCtor(function(resolve) {
          if (owner && owner.cancelled) return;
          const waiter = {
            resolve,
            owner,
            remove() {
              removeItem(waiting, waiter);
            },
          };
          arrPush(waiting, waiter);
          if (owner) {
            arrPush(owner.waiters, waiter);
          }
        });
      },
    };
    if (withFire) {
      sig.Fire = fire;
      sig.Version = function() { return version; };
    }
    return { signal: sig, fire };
  }

  function makeAsync(submit) {
    return function() {
      const self = this;
      const owner = activeSpawn;
      const args = arguments;
      const argc = args.length;
      return new PromiseCtor(function(resolve, reject) {
        const settle = function(ok, val) {
          settleForOwner(owner, ok ? resolve : reject, val);
        };
        try {
          if (argc === 0) {
            fnCall(submit, self, settle);
          } else if (argc === 1) {
            fnCall(submit, self, settle, args[0]);
          } else if (argc === 2) {
            fnCall(submit, self, settle, args[0], args[1]);
          } else {
            const callArgs = createObj(null);
            callArgs[0] = settle;
            for (let i = 0; i < argc; i++) {
              callArgs[i + 1] = args[i];
            }
            callArgs.length = argc + 1;
            fnApply(submit, self, callArgs);
          }
        } catch (err) {
          reject(err);
        }
      });
    };
  }

  // ---- Zero-build JSX runtime (`ui.h`, `ui.Fragment`, global `__rune_jsx`, `__rune_frag`) ----

  const FRAGMENT = objFreeze(createObj(null));

  function pushJsxChild(item, out) {
    if (item === null || item === undefined || item === false || item === true) {
      return;
    }
    if (isArray(item)) {
      for (let i = 0; i < item.length; i++) {
        pushJsxChild(item[i], out);
      }
      return;
    }
    arrPush(out, item);
  }

  const CONTAINER_TAGS = createObj(null);
  CONTAINER_TAGS.box = true;
  CONTAINER_TAGS.row = true;
  CONTAINER_TAGS.col = true;
  CONTAINER_TAGS.scroll = true;
  CONTAINER_TAGS.spacer = true;
  CONTAINER_TAGS.divider = true;

  const JSX_BUILTINS = ["row", "col", "box", "spacer", "text", "rich", "virtualList"];

  function isReservedJsxTag(k) {
    return k === "h" || k === "Fragment" || k === "each" || k === "hex";
  }

  function installLazyHostNodes(ui, names, materialize) {
    const desc = createObj(null);
    desc.configurable = true;
    desc.enumerable = true;
    const cachedByIdx = [];
    const lazyGetByIdx = [];

    function defineData(target, name, v) {
      const d = createObj(null);
      d.value = v;
      d.writable = true;
      d.enumerable = true;
      d.configurable = true;
      defineProp(target, name, d);
    }

    function getOrMaterialize(idx) {
      let fn = cachedByIdx[idx];
      if (fn === undefined) {
        fn = materialize(idx);
        cachedByIdx[idx] = fn;
      }
      return fn;
    }

    function read(name, idx, getter) {
      const fn = getOrMaterialize(idx);
      const cur = getOwnPropDesc(ui, name);
      if (cur && cur.get === getter && cur.configurable) {
        try {
          defineData(ui, name, fn);
        } catch (_) {}
      }
      return fn;
    }

    for (let i = 0; i < names.length; i++) {
      const name = names[i];
      const idx = i;
      const getter = function() {
        return read(name, idx, getter);
      };
      const setter = function(v) {
        defineData(this, name, v);
      };
      lazyGetByIdx[idx] = getter;
      desc.get = getter;
      desc.set = setter;
      defineProp(ui, name, desc);
    }

    return {
      resolve(tag) {
        const idx = materialize(tag);
        if (typeof idx !== "number") return undefined;
        return getOrMaterialize(idx);
      },
      isOwnLazyGetter(name, fn) {
        const idx = materialize(name);
        return typeof idx === "number" && lazyGetByIdx[idx] === fn;
      },
    };
  }

  function makeJsx(ui, lazyState, touchedUi) {
    // Snapshot own data-property UI constructors on `@rune/ui` into a null-prototype map so JSX
    // dispatch is immune to prototype pollution or later tampering of the module object.
    // When host setup did not touch `@rune/ui`, snapshot only the 7 built-ins (staying below
    // the property-index map threshold) without scanning or triggering lazy host-node getters;
    // custom host nodes resolve on first JSX tag use via `resolveHostNode` (sharing the same
    // materialized function cache as `ui[name]`, while `lazyState` and `lazyGetByIdx` are
    // dropped once `makeJsx` returns).
    const resolveHostNode = lazyState ? lazyState.resolve : null;
    const isOwnLazyGetter = lazyState ? lazyState.isOwnLazyGetter : null;
    const registry = createObj(null);
    let allowedLazy = null;
    if (!touchedUi && resolveHostNode) {
      for (let i = 0; i < JSX_BUILTINS.length; i++) {
        const k = JSX_BUILTINS[i];
        const desc = getOwnPropDesc(ui, k);
        if (desc && "value" in desc && typeof desc.value === "function") {
          registry[k] = desc.value;
        }
      }
    } else if (!touchedUi) {
      for (let i = 0; i < JSX_BUILTINS.length; i++) {
        const k = JSX_BUILTINS[i];
        const v = ui[k];
        if (typeof v === "function") registry[k] = v;
      }
    } else {
      const uiKeys = objKeys(ui);
      for (let i = 0; i < uiKeys.length; i++) {
        const k = uiKeys[i];
        if (isReservedJsxTag(k)) continue;
        const desc = getOwnPropDesc(ui, k);
        if (desc && "value" in desc) {
          if (typeof desc.value === "function") {
            registry[k] = desc.value;
          }
        } else if (desc && desc.get) {
          if (isOwnLazyGetter && isOwnLazyGetter(k, desc.get)) {
            if (!allowedLazy) allowedLazy = createObj(null);
            allowedLazy[k] = true;
          } else {
            const v = ui[k];
            if (typeof v === "function") registry[k] = v;
          }
        }
      }
    }

    function h(tag, props) {
      const argc = arguments.length;
      if (props !== null && props !== undefined && (typeof props !== "object" || isArray(props))) {
        throw new TypeErrorCtor("JSX props must be an object, null, or undefined");
      }
      if (tag === FRAGMENT) {
        const flat = [];
        for (let i = 2; i < argc; i++) {
          pushJsxChild(arguments[i], flat);
        }
        // Preserve empty arrays so optional render callbacks distinguish <></> from null/undefined.
        return flat;
      }
      if (typeof tag === "function") {
        let nextProps;
        if (argc <= 2) {
          nextProps = props != null ? props : createObj(null);
        } else {
          nextProps = createObj(null);
          if (props != null) {
            const pKeys = objKeys(props);
            for (let i = 0; i < pKeys.length; i++) {
              const k = pKeys[i];
              nextProps[k] = props[k];
            }
          }
          if (argc === 3) {
            nextProps.children = arguments[2];
          } else {
            const list = [];
            for (let i = 2; i < argc; i++) {
              arrPush(list, arguments[i]);
            }
            nextProps.children = list;
          }
        }
        return tag(nextProps);
      }
      if (typeof tag === "string") {
        let ctor = registry[tag];
        if (
          ctor === undefined &&
          resolveHostNode &&
          !isReservedJsxTag(tag) &&
          (!touchedUi || (allowedLazy && allowedLazy[tag]))
        ) {
          const resolved = resolveHostNode(tag);
          if (typeof resolved === "function") {
            registry[tag] = resolved;
            ctor = resolved;
          }
        }
        if (typeof ctor !== "function") {
          throw new TypeErrorCtor("unknown JSX element <" + tag + ">");
        }
        const flat = [];
        for (let i = 2; i < argc; i++) {
          pushJsxChild(arguments[i], flat);
        }
        if (tag === "text") {
          let out = "";
          for (let i = 0; i < flat.length; i++) {
            const c = flat[i];
            if (typeof c === "string") {
              out += c;
            } else if (typeof c === "number") {
              out += StringCtor(c);
            } else {
              throw new TypeErrorCtor(
                "JSX <text> children must be strings or numbers, got " +
                  typeof c +
                  " (use <rich> for inline styled elements)"
              );
            }
          }
          return props != null ? fnCall(ctor, ui, out, props) : fnCall(ctor, ui, out);
        }
        if (tag === "rich") {
          return props != null ? fnCall(ctor, ui, flat, props) : fnCall(ctor, ui, flat);
        }
        if (tag === "virtualList") {
          return props != null ? fnCall(ctor, ui, props) : fnCall(ctor, ui);
        }
        if (!CONTAINER_TAGS[tag] && flat.length > 0) {
          let allText = true;
          for (let i = 0; i < flat.length; i++) {
            const t = typeof flat[i];
            if (t !== "string" && t !== "number") {
              allText = false;
              break;
            }
          }
          if (allText) {
            let label = "";
            for (let i = 0; i < flat.length; i++) {
              label += typeof flat[i] === "string" ? flat[i] : StringCtor(flat[i]);
            }
            return props != null ? fnCall(ctor, ui, label, props) : fnCall(ctor, ui, label);
          }
        }
        if (flat.length > 0) {
          return props != null ? fnCall(ctor, ui, props, flat) : fnCall(ctor, ui, flat);
        }
        return props != null ? fnCall(ctor, ui, props) : fnCall(ctor, ui);
      }
      throw new TypeErrorCtor("invalid JSX element type: " + typeof tag);
    }

    return { h, Fragment: FRAGMENT };
  }

  const consoleObj = {
    debug(...args) { host(5, 0, args); },
    log(...args) { host(5, 0, args); },
    info(...args) { host(5, 0, args); },
    warn(...args) { host(5, 1, args); },
    error(...args) { host(5, 2, args); },
  };

  return {
    task,
    console: consoleObj,
    setTimeout: setTimeoutFn,
    clearTimeout: clearTimerFn,
    setInterval: setIntervalFn,
    clearInterval: clearTimerFn,
    AbortController: AbortControllerCtor,
    AbortSignal: AbortSignalCtor,
    disposeSignal: disposePair.signal,
    abortDispose(reason) {
      disposePair.trigger(
        reason !== undefined ? makeNamedError("AbortError", StringCtor(reason)) : undefined
      );
    },
    signal() { return makeSignal(false); },
    scriptSignal() { return makeSignal(true).signal; },
    asyncFn: makeAsync,
    installLazyHostNodes,
    makeJsx,
    runTask(fn, ...args) { return runCatching(fn, args); },
  };
  },
};
