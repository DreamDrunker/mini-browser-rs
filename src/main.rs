use std::sync::mpsc;

use crate::{
    css::{StyledTree, Stylesheet},
    dom::DomTree,
    layout::{LayoutTree, MockMeasurer},
    net::{HttpMethod, NetRequest, Url, spawn_network_thread},
    paint::DisplayTree,
};

mod css;
mod dom;
mod layout;
mod net;
mod paint;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let raw_url = std::env::args().nth(1).unwrap_or_else(|| {
            "data:text/html,<style>.card{background-color:yellow;padding:10px;}</style>\
             <div class=\"card\"><h1>Mini Browser</h1><p>Visit <a href=\"https://example.com\">docs</a></p></div>"
                .to_string()
        });
    let url = Url::parse(raw_url.as_str())?;
    let net_tx = spawn_network_thread();
    let (reply_tx, reply_rx) = mpsc::channel();
    net_tx.send(NetRequest {
        top_level_origin: url.origin(),
        url,
        method: HttpMethod::Get,
        reply_to: reply_tx,
    })?;
    let response = reply_rx.recv()??;
    let dom = DomTree::parse(&response.body);
    let sheets = Stylesheet::from_dom(&dom);
    let styled = StyledTree::compute(&dom, &sheets);
    let layout = LayoutTree::build(&dom, &styled, &MockMeasurer, 800.0);
    let display_tree = DisplayTree::build(&dom, &layout, &styled);

    println!("{display_tree:#?}");
    Ok(())
}
