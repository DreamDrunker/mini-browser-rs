use crate::{
    css::{StyledTree, Stylesheet},
    dom::DomTree,
    layout::{LayoutTree, MockMeasurer},
    paint::DisplayTree,
};

mod css;
mod dom;
mod layout;
mod net;
mod paint;

fn main() {
    let html = r#"
           <html>
               <head>
                   <style>
                       .card { background-color: yellow; padding: 10px; }
                       .moved { transform: translate(12px, 4px); }
                   </style>
               </head>
               <body>
                   <div class="card">
                       <h1>Mini Browser</h1>
                       <p>Visit <a href="https://example.com">docs</a></p>
                   </div>
                   <div class="moved">
                       <input value="search">
                       <button>Go</button>
                   </div>
               </body>
           </html>
       "#;
    let dom = DomTree::parse(html);
    let sheets = Stylesheet::from_dom(&dom);
    let styled = StyledTree::compute(&dom, &sheets);
    let layout = LayoutTree::build(&dom, &styled, &MockMeasurer, 800.0);
    let display_tree = DisplayTree::build(&dom, &layout, &styled);

    println!("{display_tree:#?}");
}
