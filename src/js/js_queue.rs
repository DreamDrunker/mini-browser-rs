use std::{cell::RefCell, collections::VecDeque, rc::Rc};

use boa_engine::{
    Context, JsValue,
    job::{Job, JobExecutor},
};

#[derive(Default)]
pub struct MicrotaskQueue {
    queue: RefCell<VecDeque<Job>>,
}

impl MicrotaskQueue {
    pub fn len(&self) -> usize {
        self.queue.borrow().len()
    }
}

impl JobExecutor for MicrotaskQueue {
    fn enqueue_job(self: Rc<Self>, job: Job, _context: &mut Context) {
        if matches!(job, Job::PromiseJob(_) | Job::GenericJob(_)) {
            self.queue.borrow_mut().push_back(job);
        }
    }
    fn run_jobs(self: Rc<Self>, context: &mut Context) -> boa_engine::JsResult<()> {
        loop {
            let Some(job) = self.queue.borrow_mut().pop_front() else {
                break;
            };
            let result = match job {
                Job::PromiseJob(job) => job.call(context),
                Job::GenericJob(job) => job.call(context),
                _ => Ok(JsValue::undefined()),
            };
            context.clear_kept_objects();
            result?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, Instant};

    use boa_engine::Source;

    use super::*;
    use crate::scheduler::TaskScheduler;

    #[test]
    fn drains_native_promises_async_await_and_nested_microtasks_in_fifo_order() {
        let queue = Rc::new(MicrotaskQueue::default());
        let mut ctx = Context::builder()
            .job_executor(queue.clone())
            .build()
            .expect("build boa context");

        ctx.eval(Source::from_bytes(
            r#"
            var log = [];
            log.push("sync1");
            Promise.resolve().then(function () {
                log.push("micro1");
                Promise.resolve().then(function () {
                    log.push("nested_micro");
                });
            });
            (async function () {
                await Promise.resolve();
                log.push("await_resume");
            })();
            Promise.resolve().then(function () {
                log.push("micro2");
            });
            log.push("sync2");
            "#,
        ))
        .expect("eval script");

        // eval 只跑同步代码，微任务尚停留在队列中
        assert!(queue.len() >= 2);
        let before = ctx
            .eval(Source::from_bytes(r#"log.join(",")"#))
            .unwrap()
            .to_string(&mut ctx)
            .unwrap()
            .to_std_string_escaped();
        assert_eq!(before, "sync1,sync2");

        ctx.run_jobs().expect("run microtasks");
        assert_eq!(queue.len(), 0);

        let after = ctx
            .eval(Source::from_bytes(r#"log.join(",")"#))
            .unwrap()
            .to_string(&mut ctx)
            .unwrap()
            .to_std_string_escaped();
        assert_eq!(after, "sync1,sync2,micro1,await_resume,micro2,nested_micro");
    }

    #[test]
    fn drains_microtasks_before_zero_delay_macrotask_and_render_frame() {
        let queue = Rc::new(MicrotaskQueue::default());
        let mut ctx = Context::builder()
            .job_executor(queue.clone())
            .build()
            .expect("build boa context");

        let mut scheduler = TaskScheduler::default();
        let base = Instant::now();
        scheduler.enqueue("script");

        let mut events: Vec<String> = Vec::new();

        // 模拟 Tab 主循环第 1 圈：执行宏任务 "script"，紧接着清空全部微任务
        if let Some("script") = scheduler.pop_ready(base) {
            ctx.eval(Source::from_bytes(
                r#"
                var microLog = [];
                microLog.push("macro_sync");
                Promise.resolve().then(function () {
                    microLog.push("micro1");
                    Promise.resolve().then(function () {
                        microLog.push("micro_nested");
                    });
                });
                "#,
            ))
            .unwrap();
            // 同时模拟该脚本注册了 setTimeout(0) 和 requestAnimationFrame
            scheduler.schedule_after(base, Duration::ZERO, "timer0");
            scheduler.request_frame(base);

            ctx.run_jobs().unwrap();
            let recorded = ctx
                .eval(Source::from_bytes(r#"microLog.join(",")"#))
                .unwrap()
                .to_string(&mut ctx)
                .unwrap()
                .to_std_string_escaped();
            events.extend(recorded.split(',').map(String::from));
        }

        // 第 2 圈：才轮到 0ms 宏任务，再之后到 16ms 渲染帧
        if let Some(task) = scheduler.pop_ready(base) {
            events.push(task.to_string());
        }
        if scheduler.take_due_frame(base + Duration::from_millis(16)) {
            events.push("render".to_string());
        }

        assert_eq!(
            events,
            vec!["macro_sync", "micro1", "micro_nested", "timer0", "render"]
        );
    }
}
