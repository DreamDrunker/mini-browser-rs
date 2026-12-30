use crate::dom::NodeId;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XhrRequest {
    pub method: String,
    pub url: String,
    pub body: Option<String>,
    pub is_async: bool,
    pub request_id: u64,
}

pub trait JsHost {
    fn log(&self, message: &str);
    fn query_selector_all(&self, selector: &str) -> Vec<NodeId>;
    fn get_attribute(&self, node: NodeId, name: &str) -> Option<String>;
    fn set_attribute(&self, node: NodeId, name: &str, value: &str);
    fn set_inner_html(&self, node: NodeId, html: &str);
    fn set_timeout(&self, callback_id: u64, delay_ms: u64);
    fn xhr_send(&self, request: XhrRequest) -> Result<Option<String>, String>;
    fn request_animation_frame(&self);
}
