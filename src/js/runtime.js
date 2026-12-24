const console = {
  log(...args) {
    __host_log(args.map(String).join(" "))
  }
}

const LISTENERS = new Map()
class Node {
  constructor(handle) {
    this.handle = handle
  }
  getAttribute(attr) {
    return __host_get_attribute(this.handle, String(attr))
  }
  setAttribute(attr, value) {
    __host_set_attribute(this.handle, String(attr), String(value))
  }
  set innerHTML(html) {
    __host_set_inner_html(this.handle, String(html))
  }
  addEventListener(type, listener) {
    let byType = LISTENERS.get(this.handle)
    if (!byType) {
      byType = new Map()
      LISTENERS.set(this.handle, byType)
    }
    let list = byType.get(type)
    if (!list) {
      list = []
      byType.set(type, list)
    }
    list.push(listener)
  }
  dispatchEvent(event) {
    const list = LISTENERS.get(this.handle)?.get(event.type) ?? []
    for (const listener of list) {
      listener.call(this, event)
    }
    return event.do_default
  }
}

class Event {
  constructor(type) {
    this.type = type
    this.do_default = true
  }
  preventDefault() {
    this.do_default = false
  }
}

const document = {
  querySelectorAll(selector) {
    return __host_query_selector_all(String(selector)).map(h => new Node(h))
  }
}

function __dispatchEvent(handle, type) {
  return new Node(handle).dispatchEvent(new Event(type))
}

const SET_TIMEOUT_REQUESTS = new Map()
let nextTimeoutId = 1

function setTimeout(callback, delay = 0) {
  const id = nextTimeoutId ++
  SET_TIMEOUT_REQUESTS.set(id, callback)
  __host_set_timeout(id, Number(delay))
  return id
}

function __runSetTimeout(id) {
  const callback = SET_TIMEOUT_REQUESTS.get(id)
  SET_TIMEOUT_REQUESTS.delete(id)
  callback?.()
}

const XHR_REQUEST = new Map()
let nextXhrId = 1

class XMLHttpRequest {
  constructor() {
    this.handle = nextXhrId++
    this.method = "GET"
    this.url = ""
    this.is_async = true
    this.responseText = ""
    XHR_REQUEST.set(this.handle, this)
  }
  open(method, url, is_async = true) {
    this.method = String(method)
    this.url = String(url)
    this.is_async = Boolean(is_async)
  }
  send(body = null) {
    const payload = body == null ? null : String(body)
    const response = __host_xhr_send(
      this.method,
      this.url,
      payload,
      this.is_async,
      this.handle
    )
    if (!this.is_async) {
      this.responseText = response ?? ""
      XHR_REQUEST.delete(this.handle)
    }
  }
}

function __runXHROnload(id, body) {
  const xhr = XHR_REQUEST.get(id)
  XHR_REQUEST.delete(id)
  if (!xhr) return
  xhr.responseText = body
  xhr.onload?.(new Event("load"))
}

let rafListeners = []
function requestAnimationFrame(callback) {
  rafListeners.push(callback)
  __host_request_animation_frame()
}

function __runRAFHandlers() {
  const listeners = rafListeners
  rafListeners = []
  for (const callback of listeners) {
    callback()
  }
}
