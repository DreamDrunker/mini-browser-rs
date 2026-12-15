# ARCHITECTURE.md — mini-browser-rs 架构与开发规范

本文档定义 `mini-browser-rs` 的模块边界、数据流签名、线程通信协议、编码约束与里程碑验收标准，作为后续开发与代码评审的基准。

---

## 一、设计约束

1. **禁止模糊文件命名**
   不使用 `core.rs`、`models.rs`、`utils.rs`、`helpers.rs`、`common.rs`。每个文件名直接对应单一职责（如 `block.rs`、`flex.rs`、`cascade.rs`、`cookie.rs`）。
2. **数据结构与转换阶段分离**
   - 数据文件只定义 `struct`/`enum` 及只读查询/迭代方法（如 `dom/tree.rs`、`css/value.rs`、`layout/box_tree.rs`）；
   - 阶段文件只放输入不可变引用、返回新产物的转换函数（如 `dom/tree_builder.rs`、`css/cascade.rs`、`paint/builder.rs`）；
   - 单文件控制在 150–250 行以内，超出按子职责拆分。
3. **通用操作内聚在数据结构上**
   树遍历、命中检测、坐标变换等能力作为对应类型的方法实现（如 `DomTree::preorder()`、`LayoutTree::hit_test(point)`），不在消费方模块重复编写独立辅助函数。
4. **单一门面导出（Facade）**
   采用 Rust 2018+ 模块布局：每个顶层模块仅通过同名入口文件（如 `src/dom.rs`、`src/css.rs`）的 `pub use` 暴露最小公共接口，内部子模块默认私有（`mod xxx;`），不使用传统 `mod.rs`。跨模块调用一律通过顶层门面导入（如 `use crate::css::{ComputedStyle, StyledTree};`）。
5. **渲染管线无隐式原地修改**
   - `StyledTree::compute` 仅借用 `&DomTree`，返回独立的 `StyledTree`；
   - `LayoutTree::build` 仅借用 `&DomTree` 与 `&StyledTree`，返回独立的 `LayoutTree`；
   - `DisplayTree::build` 返回独立的 `DisplayTree`，不通过可变切片参数向外部容器追加数据。
6. **Arena 存储模型**
   `DomTree` 与 `LayoutTree` 使用扁平 `Vec` 配合 `Copy` 索引类型（`NodeId(usize)`、`LayoutId(usize)`）组织父子关系。核心渲染管线（`dom` / `css` / `layout` / `paint`）内部不使用 `Rc<RefCell<>>`；`NodeId` 直接复用为 JS 侧 DOM 句柄。

---

## 二、分层依赖规则

模块严格自底向上单向依赖，禁止同层互引或反向引用：

```text
Layer 0 (基础领域):         dom/        net/
                             │
Layer 1 (样式系统):         css/      (仅依赖 dom)
                             │
Layer 2 (布局引擎):        layout/    (仅依赖 dom, css; 通过 trait TextMeasurer 解耦字体后端)
                             │
Layer 3 (绘制树):          paint/     (仅依赖 dom, css, layout)
                             │
Layer 4 (调度与脚本):   scheduler/    js/ (通过 trait JsHost 解耦，不依赖 browser)
                             │
Layer 5 (协调与平台):    browser/    renderer/ (winit + tiny-skia + softbuffer + fontdue)
```

关键边界检查：
- `dom` 不依赖 `css`、`layout`、`paint`、`js`；
- `layout` 不依赖 `paint`、`renderer`、`winit`、`fontdue`；
- `js` 不依赖 `browser`，仅面向 `trait JsHost` 编程；
- `net` 不依赖任何渲染或 JS 模块，仅收发纯数据消息。

---

## 三、目录结构与文件职责

```text
src/
├── main.rs                    # CLI 解析、启动网络与 UI 线程、运行 winit 事件循环
│
├── dom.rs                     # 门面导出: DomTree, NodeId, DomNode, NodeKind, ElementData
├── dom/                       # 文档树与两段式 HTML 解析
│   ├── tree.rs                # Arena 存储、节点增删、preorder() 遍历
│   ├── tokenizer.rs           # 词法状态机: &str -> Vec<Token>（Data / ScriptData / 注释 / 属性）
│   └── tree_builder.rs        # 树构建状态机: Vec<Token> -> DomTree（InsertionMode + open_elements 栈 + Reprocess）
│
├── css.rs                     # 门面导出: Stylesheet, ComputedStyle, StyledTree
├── css/                       # 样式解析、强类型值与层叠计算
│   ├── value.rs               # Display, FlexDirection, JustifyContent, AlignItems, Color, Edges, Transform, Transition, ComputedStyle
│   ├── selector.rs            # Selector (#id / .class / tag / 复合 / 后代) 与特异性三元组 (id, class, tag)
│   ├── tokenizer.rs           # CSS 词法器: &str -> Vec<CssToken>（注释 / 标识符 / 数值+单位 / 符号）
│   ├── parser.rs              # Stylesheet::parse(&str), Declaration::parse_inline(&str)（声明级容错）
│   ├── cascade.rs             # StyledTree::compute(&DomTree, &[Stylesheet]) -> StyledTree
│   └── default_ua.css         # 默认 UA 样式表（include_str! 编译期内嵌）
│
├── layout.rs                  # 门面导出: TextMeasurer, LayoutTree, LayoutId, Rect
├── layout/                    # 纯计算排版引擎（无 GUI 依赖）
│   ├── metrics.rs             # trait TextMeasurer + 单元测试用 MockMeasurer
│   ├── box_tree.rs            # LayoutTree Arena、LayoutBox、LayoutKind、Rect、hit_test(x, y)
│   ├── builder.rs             # LayoutTree::build 与 LayoutBuilder（按 Display 统一派发）
│   ├── block.rs               # 块级流（BFC）布局与匿名块盒包装
│   ├── inline.rs              # 行内流（IFC）换行、基线对齐与表单控件盒
│   └── flex.rs                # Flexbox 主轴/交叉轴分配、justify-content / align-items / gap
│
├── paint.rs                   # 门面导出: DisplayCommand, DisplayTree, LayerId
├── paint/                     # 独立绘制树与合成层数据结构
│   ├── command.rs             # DisplayCommand (Rect / Text / Line / Outline / TransformLayer)
│   └── builder.rs             # DisplayTree::build(&DomTree, &LayoutTree, &StyledTree) -> DisplayTree
│
├── net.rs                     # 门面导出: Url, NetRequest, NetResponse, SecurityPolicy, spawn_network_thread
├── net/                       # 常驻网络线程（独占状态，无锁）
│   ├── url.rs                 # URL 解析（http/https/file/data/about）、resolve、origin
│   ├── http.rs                # HTTP 请求/响应、重定向、gzip/chunked
│   ├── cookie.rs              # CookieJar 与 SameSite=Lax 发送策略
│   ├── cache.rs               # HTTP 缓存（同时保存响应头与正文，保留 CSP）
│   └── security.rs            # CspPolicy、同源策略、SecurityError
│
├── scheduler.rs               # 门面导出: EventLoop, MacroTask, DirtyLevel, TranslateAnimation
├── scheduler/                 # 事件循环、渲染脏分级与过渡动画
│   ├── task.rs                # MacroTask (LoadUrl / RunScript / TimerFired / XhrLoaded / UiEvent)
│   ├── dirty.rs               # DirtyLevel (Clean / CompositeOnly / PaintOnly / FullLayout)
│   └── animation.rs           # TranslateAnimation 60fps 线性插值器
│
├── js.rs                      # 门面导出: JsRuntime, JsHost
├── js/                        # Boa JS 引擎与原生 Promise 微任务
│   ├── host.rs                # trait JsHost（DOM/属性/事件/Timer/XHR/rAF 桥接接口）
│   ├── job_queue.rs           # 实现 boa_engine::job::JobQueue，接入原生 Promise 微任务队列
│   └── runtime.rs             # 向 Boa 注册 document / Node / XMLHttpRequest / setTimeout / rAF
│
├── browser.rs                 # 门面导出: BrowserApp, ChromeAction
├── browser/                   # 多线程协调、Chrome 外壳与合成器
│   ├── protocol.rs            # 线程间消息定义: UiToTab, TabToUi, AppEvent
│   ├── chrome.rs              # 纯函数 Chrome 外壳（标签栏/地址栏/后退 -> 绘制命令 + ChromeAction）
│   ├── tab_thread.rs          # Tab 渲染主线程循环（事件循环 + 渲染管线 + 帧提交）
│   └── compositor.rs          # UI 侧合成器（持有已提交 DisplayTree，独立处理滚动与 transform 合成）
│
├── renderer.rs                # 门面导出: FontEngine, SoftwareCanvas
└── renderer/                  # 平台窗口与光栅化后端
    ├── font.rs                # fontdue 字体加载、实现 TextMeasurer、字形缓存
    └── canvas.rs              # tiny-skia + softbuffer 执行 DisplayTree 绘制与窗口呈现
```

---

## 四、核心管线签名与线程协议

### 1. 渲染管线纯函数签名

```rust
DomTree::parse(input: &str) -> DomTree
Stylesheet::parse(input: &str) -> Stylesheet
StyledTree::compute(dom: &DomTree, sheets: &[Stylesheet]) -> StyledTree
LayoutTree::build(
    dom: &DomTree,
    styled: &StyledTree,
    measurer: &dyn TextMeasurer,
    viewport_width: f32,
) -> LayoutTree
DisplayTree::build(
    dom: &DomTree,
    layout: &LayoutTree,
    styled: &StyledTree,
) -> DisplayTree
```

### 2. 渲染脏分级状态机

```rust
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum DirtyLevel {
    Clean = 0,         // 无变更，跳过渲染
    CompositeOnly = 1, // 仅 transform 动画偏移变化，跳过 Style / Layout / Paint
    PaintOnly = 2,     // 仅视觉属性（如 color / background-color）变化，跳过 Layout
    FullLayout = 3,    // DOM 或几何属性变化，执行完整 Style -> Layout -> Paint
}
```

### 3. 三线程通信协议

```mermaid
flowchart LR
    UI["UI / 合成线程 (winit)"] -->|"mpsc: UiToTab"| TAB["Tab 渲染主线程"]
    TAB -->|"EventLoopProxy: TabToUi"| UI
    TAB -->|"mpsc: NetRequest"| NET["常驻网络线程"]
    NET -->|"mpsc: NetResponse"| TAB
```

- **`UiToTab`**（UI → Tab，通过 `mpsc::Sender`）：
  `LoadUrl(Url)`、`Click(f32, f32)`、`KeyInput(char)`、`Backspace`、`Resize(u32, u32)`、`GoBack`
- **`TabToUi`**（Tab → UI，通过 `winit::event_loop::EventLoopProxy<TabToUi>`，可在窗口休眠时立即唤醒重绘）：
  - `CommitFrame { tab_id, display_tree, content_height, current_url }`（完整帧提交，转移 `DisplayTree` 所有权）
  - `UpdateLayer { tab_id, layer_id, translation: (f32, f32) }`（仅合成通道：只更新指定图层平移量，不重建绘制树）
- **`NetRequest` / `NetResponse`**（Tab ↔ 网络线程）：
  网络线程独占 `CookieJar`、`HttpCache` 与连接状态，避免跨线程共享锁；响应回传后作为 `MacroTask::NetLoaded` 进入目标 Tab 队列。

### 4. Boa JS 引擎与 Tab 状态边界

- Tab 线程内部，`boa_engine::Context` 执行 JS 回调时需要回调宿主修改 DOM 或投递任务。该可变共享边界严格限制在 `browser/tab_thread.rs` 与 `js/host.rs` 的 `JsHost` 桥接层（线程局部 `Rc<RefCell<TabState>>`），不向 `dom` / `css` / `layout` / `paint` 扩散。
- `js/job_queue.rs` 实现 `boa_engine::job::JobQueue`：JS 执行 `Promise.resolve().then(...)` 时自动入队；`EventLoop` 在每个 `MacroTask` 和 `rAF` 回调结束后调用 `context.run_jobs()` 清空微任务队列。

---

## 五、编码与测试约定

- **错误处理**：可恢复错误使用强类型 `enum`（配合 `thiserror`），生产路径避免无保护的 `.unwrap()`。
- **静态检查**：每次提交前通过 `cargo test` 与 `cargo clippy -- -D warnings`。
- **测试分层**：`dom`、`css`、`layout`、`paint`、`net::security`、`scheduler` 全部编写无头单元测试，不依赖 GUI 窗口。
- **提交节奏**：每个里程碑拆成独立小步，每步“先定类型签名 → 写实现 → 跑单测验收 → 提交”。

---

## 六、里程碑验收清单

| 里程碑 | 验收标准 |
|---|---|
| **M1 · 纯函数渲染内核** | `cargo test` 覆盖 HTML 容错解析、CSS 选择器与层叠继承、Block/Inline 布局（使用 `MockMeasurer`）、`DisplayTree` 与 `TransformLayer` 生成；确认管线不修改输入树 |
| **M2 · Flexbox 与窗口渲染** | 单测覆盖 `flex-direction`（`row`/`column`）、`justify-content`、`align-items`、`gap` 布局坐标；`cargo run` 窗口可渲染 Flexbox 页面并支持滚轮滚动与缩放 |
| **M3 · 常驻网络线程与安全** | 独立网络线程对接现有 `server.py` 靶场：验证登录 `SameSite=Lax` Cookie、跨站 POST 拦截、同源 XHR 校验、CSP 拦截与缓存保留响应头；慢请求不阻塞 UI |
| **M4 · Chrome 外壳与交互** | 纯函数 `Chrome` 返回 `ChromeAction`；支持新建/切换 Tab、历史后退、地址栏导航、表单输入聚焦与 POST 提交 |
| **M5 · 独立 Tab 线程 + Boa JS** | Tab 运行在独立线程；单测验证原生 `Promise.resolve().then(...)` 及嵌套微任务在 `setTimeout(0)` 与渲染前执行；验证异步 XHR、切页丢弃旧回调、`rAF` 动画；验证 Tab 死循环时 UI 仍可切换标签与滚动 |
| **M6 · 双线程合成层动画** | 验证 `transition: transform` 播放期间命中 `DirtyLevel::CompositeOnly`，Tab 线程全程 **0 次 Style、0 次 Layout、0 次 Paint**，UI 线程流畅更新图层位置 |
