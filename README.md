# mini-browser-rs

用 Rust 从零写的一个学习用浏览器引擎，参考 [*Web Browser Engineering*](https://browser.engineering/)。

## 重构目的

之前跟着原书用 Python 写过一版，写下来有几个明显的问题：

- **隐式状态修改多**：样式计算、布局、绘制都在原地改字段或往外部列表塞数据，写完很难一眼看清某一阶段数据长什么样。
- **模块和文件拆分混乱**：大类膨胀、文件命名模糊（到处是 `core.py`）、工具函数散落各处。
- **受限于 Python + Tkinter**：UI 与布局测字锁死在主线程，没法真正拆出多线程架构。

## 为什么使用 Rust 重构

- **显式数据流**：借助所有权与不可变借用，将渲染流程收敛为 `DomTree → StyledTree → LayoutTree → DisplayTree` 的单向管线，消除各阶段对共享对象的原地修改。
- **类型与接口约束**：使用 `enum` 表示节点、绘制指令、安全策略与脏标记等离散状态，由编译器保证分支完备；通过 `trait` 隔离字体测量、JS 宿主等跨层依赖，避免大类膨胀与循环引用。
- **严格的模块边界**：通过同名入口文件（如 `dom.rs`、`css.rs`）统一对外暴露最小接口，内部子模块默认私有，维持自底向上的单向依赖。
- **原生多线程架构**：摆脱 Tkinter 主线程限制，基于纯 Rust 渲染栈与消息通道拆分 UI/合成、Tab 渲染与网络线程，状态由各自线程独占。

## 实现范围

覆盖一个极简浏览器的完整链路：

- **网络与安全**：URL 解析、HTTP/HTTPS 请求、重定向与缓存、Cookie（`SameSite=Lax`）、同源策略、CSP 白名单
- **HTML 与 CSS**：容错 HTML 解析器、CSS 选择器优先级、样式层叠与继承
- **布局与渲染**：Block / Inline / Flexbox 布局、文本度量与换行、`transform` 图层合成与过渡动画
- **浏览器外壳与交互**：多标签页、历史记录后退、地址栏导航、表单输入与 POST 提交
- **JS 与事件循环**：接入 `boa_engine` 执行脚本、DOM 与事件桥接、宏任务与原生 `Promise` 微任务、`setTimeout`、异步 XHR、`requestAnimationFrame`
- **多线程拆分**：将 UI/合成、Tab 渲染、网络请求拆到独立线程，通过 channel 传递消息和数据

## 技术选型

- **窗口与事件**：`winit`（跨平台窗口与键鼠输入）
- **2D 绘制与上屏**：`tiny-skia` + `softbuffer`（纯 Rust CPU 内存绘制，无 C++ 工具链依赖）
- **字体**：`fontdue`（纯 Rust 字体度量与字形光栅化，可在布局子线程安全测字宽）
- **JS 引擎**：`boa_engine`（纯 Rust ES 引擎，支持通过 `JobQueue` 接入原生 `Promise` 微任务）
- **网络与 TLS**：`rustls` + `webpki-roots` + `flate2`（手写 HTTP/1.1 解析、TLS 加密与 gzip 解压）
- **线程通信**：`std::sync::mpsc`（UI/合成、Tab、网络线程之间通过消息通道传递数据）

## 运行

环境需要 Rust 1.85+（Edition 2024）。

```bash
# 运行无头单元测试
cargo test

# 启动浏览器
cargo run -- http://example.org/

# 打开本地页面
cargo run -- file://./test.html
```

## 当前进度

- [x] M1：DOM 解析、CSS 样式计算、Block / Inline 布局与绘制树
- [ ] M2：Flexbox 布局与 `winit` / `tiny-skia` / `fontdue` 窗口渲染
- [x] M3：独立网络线程、缓存、Cookie（`SameSite=Lax`）与 CSP / 同源安全
- [x] M4：Chrome 外壳（多标签页、地址栏、历史后退）与表单提交
- [ ] M5：独立 Tab 线程、`boa_engine` 脚本桥接与 Event Loop（宏任务 / `Promise` 微任务 / `rAF`）
- [ ] M6：`DirtyLevel` 渲染分级与双线程 `transform` 合成动画

## 相关文档

- 模块划分、数据管线签名与开发约束见 [ARCHITECTURE.md](./ARCHITECTURE.md)
