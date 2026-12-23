use crate::{
    browser::protocol::TabId,
    css::{Color, FontStyle, FontWeight},
    layout::Rect,
    paint::{DisplayCommand, DisplayTree},
};

/// 浏览器顶部外壳（标签栏 + 地址栏）的固定逻辑高度（CSS 像素）。
pub const CHROME_HEIGHT: f32 = 84.0;

const TAB_BAR_HEIGHT: f32 = 38.0;
const NEW_TAB_RECT: Rect = Rect {
    x: 8.0,
    y: 6.0,
    width: 28.0,
    height: 26.0,
};
const TAB_START_X: f32 = 44.0;
const TAB_WIDTH: f32 = 140.0;
const TAB_HEIGHT: f32 = 28.0;
const TAB_GAP: f32 = 6.0;
const BACK_RECT: Rect = Rect {
    x: 8.0,
    y: 46.0,
    width: 32.0,
    height: 30.0,
};
const URL_BAR_X: f32 = 48.0;
const URL_BAR_Y: f32 = 46.0;
const URL_BAR_HEIGHT: f32 = 30.0;

/// 用户操作浏览器顶栏后产出的高层意图，由窗口主线程统一调度执行。
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChromeAction {
    NewTab,
    SelectTab(TabId),
    GoBack,
    Navigate(String),
    None,
}

/// 浏览器顶栏状态机（纯数据 + 纯函数绘制，不直接持有窗口或线程）。
///
/// 负责维护地址栏聚焦状态与输入草稿，处理顶栏点击/键盘事件并返回 `ChromeAction`，
/// 以及按当前标签列表与 URL 产出顶栏的 `DisplayTree`。
#[derive(Default)]
pub struct Chrome {
    address_focused: bool,
    url_draft: String,
}

impl Chrome {
    /// 地址栏当前是否处于输入焦点状态。
    pub fn is_address_focused(&self) -> bool {
        self.address_focused
    }

    /// 取消地址栏焦点（例如用户点击页面内容区或按下 Escape）。
    pub fn blur(&mut self) {
        self.address_focused = false;
    }

    /// 处理顶栏区域（`y < CHROME_HEIGHT`）内的一次鼠标点击。
    pub fn handle_click(
        &mut self,
        x: f32,
        y: f32,
        viewport_w: f32,
        tabs: &[(TabId, &str)],
        active_url: &str,
    ) -> ChromeAction {
        if NEW_TAB_RECT.contains(x, y) {
            self.address_focused = false;
            return ChromeAction::NewTab;
        }
        if let Some(&(tab_id, _)) = tabs
            .iter()
            .enumerate()
            .find(|(idx, _)| tab_rect(*idx).contains(x, y))
            .map(|(_, tab)| tab)
        {
            self.address_focused = false;
            return ChromeAction::SelectTab(tab_id);
        }
        if BACK_RECT.contains(x, y) {
            self.address_focused = false;
            return ChromeAction::GoBack;
        }
        if url_bar_rect(viewport_w).contains(x, y) {
            self.address_focused = true;
            self.url_draft = active_url.to_string();
            return ChromeAction::None;
        }
        self.address_focused = false;
        ChromeAction::None
    }

    /// 地址栏聚焦时追加一个可见字符，返回是否需要重绘顶栏。
    pub fn handle_key_input(&mut self, ch: char) -> bool {
        if !self.address_focused || ch.is_control() {
            return false;
        }
        self.url_draft.push(ch);
        true
    }

    /// 地址栏聚焦时删除末尾一个字符，返回是否需要重绘顶栏。
    pub fn handle_backspace(&mut self) -> bool {
        if !self.address_focused {
            return false;
        }
        self.url_draft.pop().is_some()
    }

    /// 地址栏聚焦时按下回车提交导航。
    pub fn handle_enter(&mut self) -> ChromeAction {
        if !self.address_focused {
            return ChromeAction::None;
        }
        self.address_focused = false;
        let target = self.url_draft.trim();
        if target.is_empty() {
            ChromeAction::None
        } else {
            ChromeAction::Navigate(target.to_string())
        }
    }

    /// 将当前顶栏（标签栏 + 工具栏 + 地址栏）纯函数绘制为一棵 `DisplayTree`。
    pub fn paint(
        &self,
        viewport_w: f32,
        tabs: &[(TabId, &str)],
        active_tab: TabId,
        active_url: &str,
    ) -> DisplayTree {
        // 1. 标签栏背景 + 工具栏背景 + 底部 1px 分隔线 + "+" 新建标签按钮
        let mut cmds = vec![
            DisplayCommand::Rect {
                rect: Rect {
                    x: 0.0,
                    y: 0.0,
                    width: viewport_w,
                    height: TAB_BAR_HEIGHT,
                },
                color: Color::rgb(229, 231, 235),
            },
            DisplayCommand::Rect {
                rect: Rect {
                    x: 0.0,
                    y: TAB_BAR_HEIGHT,
                    width: viewport_w,
                    height: CHROME_HEIGHT - TAB_BAR_HEIGHT,
                },
                color: Color::WHITE,
            },
            DisplayCommand::Line {
                x1: 0.0,
                y1: CHROME_HEIGHT - 0.5,
                x2: viewport_w,
                y2: CHROME_HEIGHT - 0.5,
                color: Color::rgb(203, 213, 225),
                thickness: 1.0,
            },
            DisplayCommand::Rect {
                rect: NEW_TAB_RECT,
                color: Color::WHITE,
            },
            DisplayCommand::Outline {
                rect: NEW_TAB_RECT,
                color: Color::rgb(148, 163, 184),
                thickness: 1.0,
            },
            DisplayCommand::Text {
                x: NEW_TAB_RECT.x + 9.0,
                y: NEW_TAB_RECT.y + 4.0,
                text: "+".into(),
                font_size: 16.0,
                weight: FontWeight::Bold,
                style: FontStyle::Normal,
                color: Color::rgb(15, 23, 42),
            },
        ];

        // 3. 各标签页按钮
        for (idx, &(tab_id, label)) in tabs.iter().enumerate() {
            let rect = tab_rect(idx);
            let is_active = tab_id == active_tab;
            cmds.push(DisplayCommand::Rect {
                rect,
                color: if is_active {
                    Color::WHITE
                } else {
                    Color::rgb(203, 213, 225)
                },
            });
            cmds.push(DisplayCommand::Outline {
                rect,
                color: if is_active {
                    Color::rgb(148, 163, 184)
                } else {
                    Color::rgb(186, 196, 210)
                },
                thickness: 1.0,
            });
            cmds.push(DisplayCommand::Text {
                x: rect.x + 10.0,
                y: rect.y + 6.0,
                text: truncate_end(label, 14),
                font_size: 13.0,
                weight: if is_active {
                    FontWeight::Bold
                } else {
                    FontWeight::Normal
                },
                style: FontStyle::Normal,
                color: if is_active {
                    Color::rgb(15, 23, 42)
                } else {
                    Color::rgb(71, 85, 105)
                },
            });
        }

        // 4. "<" 后退按钮
        cmds.push(DisplayCommand::Rect {
            rect: BACK_RECT,
            color: Color::rgb(248, 250, 252),
        });
        cmds.push(DisplayCommand::Outline {
            rect: BACK_RECT,
            color: Color::rgb(148, 163, 184),
            thickness: 1.0,
        });
        cmds.push(DisplayCommand::Text {
            x: BACK_RECT.x + 11.0,
            y: BACK_RECT.y + 6.0,
            text: "<".into(),
            font_size: 16.0,
            weight: FontWeight::Bold,
            style: FontStyle::Normal,
            color: Color::rgb(15, 23, 42),
        });

        // 5. 地址栏
        let bar = url_bar_rect(viewport_w);
        cmds.push(DisplayCommand::Rect {
            rect: bar,
            color: if self.address_focused {
                Color::WHITE
            } else {
                Color::rgb(248, 250, 252)
            },
        });
        cmds.push(DisplayCommand::Outline {
            rect: bar,
            color: if self.address_focused {
                Color::rgb(37, 99, 235)
            } else {
                Color::rgb(203, 213, 225)
            },
            thickness: if self.address_focused { 2.0 } else { 1.0 },
        });
        let max_chars = ((bar.width - 20.0) / 8.0).max(8.0) as usize;
        let url_text = if self.address_focused {
            format!("{}|", truncate_start(&self.url_draft, max_chars))
        } else {
            truncate_end(active_url, max_chars)
        };
        cmds.push(DisplayCommand::Text {
            x: bar.x + 10.0,
            y: bar.y + 7.0,
            text: url_text,
            font_size: 14.0,
            weight: FontWeight::Normal,
            style: FontStyle::Normal,
            color: Color::rgb(15, 23, 42),
        });

        DisplayTree::from_commands(cmds)
    }
}

fn tab_rect(index: usize) -> Rect {
    Rect {
        x: TAB_START_X + index as f32 * (TAB_WIDTH + TAB_GAP),
        y: 6.0,
        width: TAB_WIDTH,
        height: TAB_HEIGHT,
    }
}

fn url_bar_rect(viewport_w: f32) -> Rect {
    Rect {
        x: URL_BAR_X,
        y: URL_BAR_Y,
        width: (viewport_w - URL_BAR_X - 8.0).max(80.0),
        height: URL_BAR_HEIGHT,
    }
}

/// 超出上限时截断末尾并追加省略号（按字符边界安全切片）。
fn truncate_end(text: &str, max_chars: usize) -> String {
    if text.chars().count() <= max_chars {
        return text.to_string();
    }
    let keep = max_chars.saturating_sub(1);
    let mut out: String = text.chars().take(keep).collect();
    out.push('…');
    out
}

/// 编辑长地址时保留尾部字符，让光标始终落在地址栏可视范围内。
fn truncate_start(text: &str, max_chars: usize) -> String {
    let count = text.chars().count();
    if count <= max_chars {
        return text.to_string();
    }
    text.chars().skip(count - max_chars).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_tab_back_and_address_bar_interactions() {
        let mut chrome = Chrome::default();
        let tabs = [(TabId(0), "example.com"), (TabId(1), "localhost")];

        // 点 "+" 新建标签
        assert_eq!(
            chrome.handle_click(16.0, 16.0, 800.0, &tabs, "http://example.com/"),
            ChromeAction::NewTab
        );
        // 点第二个标签切换
        let second = tab_rect(1);
        assert_eq!(
            chrome.handle_click(
                second.x + 10.0,
                second.y + 10.0,
                800.0,
                &tabs,
                "http://example.com/"
            ),
            ChromeAction::SelectTab(TabId(1))
        );
        // 点 "<" 后退
        assert_eq!(
            chrome.handle_click(16.0, 56.0, 800.0, &tabs, "http://example.com/"),
            ChromeAction::GoBack
        );

        // 点地址栏进入编辑 -> 退格删掉末尾 '/' -> 追加 "about" -> 回车提交
        assert_eq!(
            chrome.handle_click(120.0, 56.0, 800.0, &tabs, "http://example.com/"),
            ChromeAction::None
        );
        assert!(chrome.is_address_focused());
        assert!(chrome.handle_backspace());
        for ch in "/about".chars() {
            assert!(chrome.handle_key_input(ch));
        }
        assert_eq!(
            chrome.handle_enter(),
            ChromeAction::Navigate("http://example.com/about".into())
        );
        assert!(!chrome.is_address_focused());
    }

    #[test]
    fn paints_tabs_controls_and_focused_cursor() {
        let mut chrome = Chrome::default();
        let tabs = [(TabId(0), "Tab 1")];
        let unfocused = chrome.paint(800.0, &tabs, TabId(0), "http://a.test/");
        assert!(
            unfocused
                .commands()
                .iter()
                .any(|c| matches!(c, DisplayCommand::Text { text, .. } if text == "http://a.test/"))
        );

        chrome.handle_click(120.0, 56.0, 800.0, &tabs, "http://a.test/");
        let focused = chrome.paint(800.0, &tabs, TabId(0), "http://a.test/");
        assert!(
            focused
                .commands()
                .iter()
                .any(|c| matches!(c, DisplayCommand::Text { text, .. } if text == "http://a.test/|"))
        );
    }
}
