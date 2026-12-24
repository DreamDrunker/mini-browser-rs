use std::{marker::PhantomData, rc::Rc};

use boa_engine::{
    Context, JsArgs, JsNativeError, JsResult, JsString, JsValue, NativeFunction, Source,
    job::GenericJob,
    js_string,
    object::builtins::JsArray,
};

use crate::{
    dom::NodeId,
    js::{JsHost, MicrotaskQueue, XhrRequest},
};

const RUNTIME_JS: &str = include_str!("runtime.js");

pub struct JsRuntime<H: JsHost + 'static> {
    ctx: Context,
    _host: PhantomData<H>,
}

impl<H: JsHost + 'static> JsRuntime<H> {
    pub fn new(host: H) -> JsResult<Self> {
        let queue = Rc::new(MicrotaskQueue::default());
        let mut ctx = Context::builder().job_executor(queue).build()?;
        ctx.insert_data(host);
        register_host_bindings::<H>(&mut ctx)?;
        ctx.eval(Source::from_bytes(RUNTIME_JS))?;
        Ok(Self {
            ctx,
            _host: PhantomData,
        })
    }
    pub fn host(&self) -> &H {
        self.ctx.get_data::<H>().expect("JsHost missing")
    }
    pub fn host_mut(&mut self) -> &mut H {
        self.ctx
            .host_defined_mut()
            .get_mut::<H>()
            .expect("JsHost missing")
    }
    pub fn eval(&mut self, script: &str) -> JsResult<JsValue> {
        self.ctx.eval(Source::from_bytes(script))
    }
    pub fn drain_microtasks(&mut self) -> JsResult<()> {
        self.ctx.run_jobs()
    }
    pub fn dispatch_event(&mut self, node: NodeId, event_type: &str) -> JsResult<bool> {
        let do_default = self.call_global(
            "__dispatchEvent",
            &[
                JsValue::from(node.0 as u32),
                JsValue::from(JsString::from(event_type)),
            ],
        )?;
        Ok(!do_default.to_boolean())
    }
    pub fn run_timeout(&mut self, callback_id: u64) -> JsResult<()> {
        self.call_global("__runSetTimeout", &[JsValue::from(callback_id as f64)])?;
        Ok(())
    }
    pub fn run_xhr_onload(&mut self, request_id: u64, body: &str) -> JsResult<()> {
        self.call_global(
            "__runXHROnload",
            &[
                JsValue::from(request_id as f64),
                JsValue::from(JsString::from(body)),
            ],
        )?;
        Ok(())
    }
    pub fn run_raf_handlers(&mut self) -> JsResult<()> {
        self.call_global("__runRAFHandlers", &[])?;
        Ok(())
    }
    pub fn call_global(&mut self, name: &str, args: &[JsValue]) -> JsResult<JsValue> {
        let func = self
            .ctx
            .global_object()
            .get(JsString::from(name), &mut self.ctx)?
            .as_callable()
            .ok_or_else(|| {
                JsNativeError::reference().with_message(format!("{name} is not callable"))
            })?;
        func.call(&JsValue::undefined(), args, &mut self.ctx)
    }
}

fn register_host_bindings<H: JsHost + 'static>(ctx: &mut Context) -> JsResult<()> {
    ctx.register_global_builtin_callable(
        js_string!("__host_log"),
        1,
        NativeFunction::from_copy_closure(|_, args, ctx| {
            let msg = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_escaped();
            ctx.host_defined_mut()
                .get_mut::<H>()
                .expect("JsHost missing")
                .log(&msg);
            Ok(JsValue::undefined())
        }),
    )?;
    ctx.register_global_builtin_callable(
        js_string!("__host_query_selector_all"),
        1,
        NativeFunction::from_copy_closure(|_, args, ctx| {
            let selector = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_lossy();
            let ids = ctx
                .get_data::<H>()
                .expect("JsHost missing")
                .query_selector_all(&selector);
            let arr = JsArray::from_iter(ids.into_iter().map(|id| JsValue::from(id.0 as u32)), ctx);
            Ok(arr.into())
        }),
    )?;
    ctx.register_global_builtin_callable(
        js_string!("__host_get_attribute"),
        2,
        NativeFunction::from_copy_closure(|_, args, ctx| {
            let node = NodeId(args.get_or_undefined(0).to_u32(ctx)? as usize);
            let name = args
                .get_or_undefined(1)
                .to_string(ctx)?
                .to_std_string_lossy();
            let val = ctx
                .get_data::<H>()
                .expect("JsHost missing")
                .get_attribute(node, &name)
                .unwrap_or_default();
            Ok(JsValue::from(JsString::from(val)))
        }),
    )?;
    ctx.register_global_builtin_callable(
        js_string!("__host_set_attribute"),
        3,
        NativeFunction::from_copy_closure(|_, args, ctx| {
            let node = NodeId(args.get_or_undefined(0).to_u32(ctx)? as usize);
            let name = args
                .get_or_undefined(1)
                .to_string(ctx)?
                .to_std_string_lossy();
            let value = args
                .get_or_undefined(2)
                .to_string(ctx)?
                .to_std_string_lossy();
            ctx.host_defined_mut()
                .get_mut::<H>()
                .expect("JsHost missing")
                .set_attribute(node, &name, &value);
            Ok(JsValue::undefined())
        }),
    )?;
    ctx.register_global_builtin_callable(
        js_string!("__host_set_inner_html"),
        2,
        NativeFunction::from_copy_closure(|_, args, ctx| {
            let node = NodeId(args.get_or_undefined(0).to_u32(ctx)? as usize);
            let html = args
                .get_or_undefined(1)
                .to_string(ctx)?
                .to_std_string_lossy();
            ctx.host_defined_mut()
                .get_mut::<H>()
                .expect("JsHost missing")
                .set_inner_html(node, &html);
            Ok(JsValue::undefined())
        }),
    )?;
    ctx.register_global_builtin_callable(
        js_string!("__host_set_timeout"),
        2,
        NativeFunction::from_copy_closure(|_, args, ctx| {
            let id = args.get_or_undefined(0).to_number(ctx)? as u64;
            let ms = args.get_or_undefined(1).to_number(ctx)?;
            let delay_ms = if ms.is_finite() && ms > 0.0 {
                ms as u64
            } else {
                0
            };
            ctx.host_defined_mut()
                .get_mut::<H>()
                .expect("JsHost missing")
                .set_timeout(id, delay_ms);
            Ok(JsValue::undefined())
        }),
    )?;
    ctx.register_global_builtin_callable(
        js_string!("__host_xhr_send"),
        5,
        NativeFunction::from_copy_closure(|_, args, ctx| {
            let method = args
                .get_or_undefined(0)
                .to_string(ctx)?
                .to_std_string_lossy();
            let url = args
                .get_or_undefined(1)
                .to_string(ctx)?
                .to_std_string_lossy();
            let body_val = args.get_or_undefined(2);
            let body = (!body_val.is_null_or_undefined())
                .then(|| body_val.to_string(ctx).map(|s| s.to_std_string_lossy()))
                .transpose()?;
            let is_async = args.get_or_undefined(3).to_boolean();
            let request_id = args.get_or_undefined(4).to_number(ctx)? as u64;
            let req = XhrRequest {
                method,
                url,
                body,
                is_async,
                request_id,
            };
            let res = ctx
                .host_defined_mut()
                .get_mut::<H>()
                .expect("JsHost missing")
                .xhr_send(req)
                .map_err(|msg| JsNativeError::error().with_message(msg))?;
            Ok(res.map_or(JsValue::null(), |s| JsValue::from(JsString::from(s))))
        }),
    )?;
    ctx.register_global_builtin_callable(
        js_string!("__host_request_animation_frame"),
        0,
        NativeFunction::from_copy_closure(|_, _, ctx| {
            ctx.host_defined_mut()
                .get_mut::<H>()
                .expect("JsHost missing")
                .request_animation_frame();
            Ok(JsValue::undefined())
        }),
    )?;
    ctx.register_global_builtin_callable(
        js_string!("queueMicrotask"),
        1,
        NativeFunction::from_copy_closure(|_, args, ctx| {
            let cb = args
                .get_or_undefined(0)
                .as_callable()
                .ok_or(JsNativeError::typ().with_message("queueMicrotask requires a callable"))?;
            let realm = ctx.realm().clone();
            ctx.enqueue_job(
                GenericJob::new(move |ctx| cb.call(&JsValue::undefined(), &[], ctx), realm).into(),
            );
            Ok(JsValue::undefined())
        }),
    )?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::*;

    #[derive(Default)]
    struct MockHost {
        logs: Vec<String>,
        selectors: HashMap<String, Vec<NodeId>>,
        attrs: HashMap<(NodeId, String), String>,
        inner_htmls: HashMap<NodeId, String>,
        timeouts: Vec<(u64, u64)>,
        xhrs: Vec<XhrRequest>,
        sync_xhr_reply: Option<String>,
        xhr_error: Option<String>,
        raf_requests: usize,
    }

    impl JsHost for MockHost {
        fn log(&mut self, message: &str) {
            self.logs.push(message.to_string());
        }

        fn query_selector_all(&self, selector: &str) -> Vec<NodeId> {
            self.selectors.get(selector).cloned().unwrap_or_default()
        }

        fn get_attribute(&self, node: NodeId, name: &str) -> Option<String> {
            self.attrs.get(&(node, name.to_string())).cloned()
        }

        fn set_attribute(&mut self, node: NodeId, name: &str, value: &str) {
            self.attrs
                .insert((node, name.to_string()), value.to_string());
        }

        fn set_inner_html(&mut self, node: NodeId, html: &str) {
            self.inner_htmls.insert(node, html.to_string());
        }

        fn set_timeout(&mut self, callback_id: u64, delay_ms: u64) {
            self.timeouts.push((callback_id, delay_ms));
        }

        fn xhr_send(&mut self, request: XhrRequest) -> Result<Option<String>, String> {
            let is_async = request.is_async;
            self.xhrs.push(request);
            if let Some(err) = &self.xhr_error {
                return Err(err.clone());
            }
            if is_async {
                Ok(None)
            } else {
                Ok(Some(
                    self.sync_xhr_reply.clone().unwrap_or_else(|| "sync-ok".into()),
                ))
            }
        }

        fn request_animation_frame(&mut self) {
            self.raf_requests += 1;
        }
    }

    #[test]
    fn runs_comment_js_validation_and_prevent_default() {
        let mut host = MockHost::default();
        let form = NodeId(1);
        let input = NodeId(2);
        let strong = NodeId(3);
        host.selectors.insert("form".into(), vec![form]);
        host.selectors.insert("input".into(), vec![input]);
        host.selectors.insert("strong".into(), vec![strong]);

        let mut rt = JsRuntime::new(host).unwrap();
        rt.eval(
            r#"
            var allow_submit = true;
            function lengthCheck() {
              var input = document.querySelectorAll("input")[0];
              var strong = document.querySelectorAll("strong")[0];
              var value = input.getAttribute("value");
              allow_submit = value.length <= 5;
              strong.innerHTML = allow_submit ? "" : "Comment too long!";
            }
            document.querySelectorAll("input")[0].addEventListener("keydown", lengthCheck);
            document.querySelectorAll("form")[0].addEventListener("submit", function (e) {
              if (!allow_submit) e.preventDefault();
            });
            "#,
        )
        .unwrap();

        // 短内容允许提交
        rt.host_mut()
            .set_attribute(input, "value", "hello");
        assert!(!rt.dispatch_event(input, "keydown").unwrap());
        assert_eq!(
            rt.host().inner_htmls.get(&strong).map(String::as_str),
            Some("")
        );
        assert!(!rt.dispatch_event(form, "submit").unwrap());

        // 超长内容显示提示并阻止提交
        rt.host_mut()
            .set_attribute(input, "value", "123456");
        assert!(!rt.dispatch_event(input, "keydown").unwrap());
        assert_eq!(
            rt.host().inner_htmls.get(&strong).map(String::as_str),
            Some("Comment too long!")
        );
        assert!(rt.dispatch_event(form, "submit").unwrap());
    }

    #[test]
    fn interleaves_promise_and_queue_microtask_and_runs_timeout_and_raf() {
        let mut rt = JsRuntime::new(MockHost::default()).unwrap();
        rt.eval(
            r#"
            Promise.resolve().then(() => console.log("promise1"));
            queueMicrotask(() => console.log("micro1"));
            Promise.resolve().then(() => console.log("promise2"));

            setTimeout(() => console.log("timer_fired"), 25);
            requestAnimationFrame(() => {
              console.log("raf1");
              requestAnimationFrame(() => console.log("raf2"));
            });
            console.log("sync", 1);
            "#,
        )
        .unwrap();

        assert_eq!(rt.host().logs, vec!["sync 1"]);
        assert_eq!(rt.host().timeouts, vec![(1, 25)]);
        assert_eq!(rt.host().raf_requests, 1);

        // 微任务按注册顺序严格 FIFO 排空
        rt.drain_microtasks().unwrap();
        assert_eq!(
            rt.host().logs,
            vec!["sync 1", "promise1", "micro1", "promise2"]
        );

        // 触发定时器回调
        rt.run_timeout(1).unwrap();
        assert_eq!(rt.host().logs.last().map(String::as_str), Some("timer_fired"));

        // 第 1 帧 rAF 只跑 raf1，并在回调内预约第 2 帧（不会在同一帧死循环）
        rt.run_raf_handlers().unwrap();
        assert_eq!(rt.host().logs.last().map(String::as_str), Some("raf1"));
        assert_eq!(rt.host().raf_requests, 2);

        rt.run_raf_handlers().unwrap();
        assert_eq!(rt.host().logs.last().map(String::as_str), Some("raf2"));
    }

    #[test]
    fn handles_sync_async_and_blocked_xhr() {
        let mut rt = JsRuntime::new(MockHost::default()).unwrap();

        // 同步 XHR
        rt.eval(
            r#"
            var s = new XMLHttpRequest();
            s.open("GET", "/sync", false);
            s.send();
            console.log("sync:" + s.responseText);
            "#,
        )
        .unwrap();
        assert_eq!(rt.host().logs, vec!["sync:sync-ok"]);
        assert!(!rt.host().xhrs[0].is_async);

        // 异步 XHR + onload
        rt.eval(
            r#"
            var a = new XMLHttpRequest();
            a.open("POST", "/api", true);
            a.onload = (e) => console.log(e.type + ":" + a.responseText);
            a.send("k=v");
            "#,
        )
        .unwrap();
        let req = rt.host().xhrs[1].clone();
        assert_eq!(req.method, "POST");
        assert_eq!(req.url, "/api");
        assert_eq!(req.body.as_deref(), Some("k=v"));
        assert!(req.is_async);

        rt.run_xhr_onload(req.request_id, "async-body").unwrap();
        assert_eq!(rt.host().logs[1], "load:async-body");

        // 同源/CSP 拦截直接抛出可捕获的 JS Error
        rt.host_mut().xhr_error = Some("blocked by CSP".into());
        rt.eval(
            r#"
            try {
              var b = new XMLHttpRequest();
              b.open("GET", "https://evil.example/x", true);
              b.send();
            } catch (err) {
              console.log("caught:" + err.message);
            }
            "#,
        )
        .unwrap();
        assert_eq!(rt.host().logs[2], "caught:blocked by CSP");
    }
}
