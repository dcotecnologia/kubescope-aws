//! AWS Resources as an extension: its page in the side menu. Ported from
//! `kubescope.aws.extension`.
//!
//! `activate` is what the app calls when it runs the extension. The page shows only for a
//! context that works with AWS. The widgets of the page itself come with the window.

use std::any::Any;
use std::sync::Arc;

use kubescope_sdk::context::Context;
use kubescope_sdk::contributions::{Factory, PageSpec};

/// The page of the RDS instances, as the side menu lists it.
fn rds_page(context: Arc<dyn Context>) -> PageSpec {
    let factory: Factory = Arc::new(|_: &mut dyn Any| Box::new(()) as Box<dyn Any>);
    PageSpec {
        section: "AWS".into(),
        group: "RDS".into(),
        title: "Instances".into(),
        factory,
        subtitle: "Databases of the AWS account of the selected context".into(),
        visible: Some(Arc::new(move || {
            context
                .aws()
                .and_then(|aws| aws.uses_aws(context.current_context().as_deref()))
                .unwrap_or(false)
        })),
        refresh: None,
    }
}

/// What runs when the app activates the extension (it calls the exported `activate`).
fn start(context: Arc<dyn Context>) -> Result<(), String> {
    context
        .add_page(rds_page(context.clone()))
        .map_err(|error| error.to_string())
}

kubescope_sdk::export_extension!(activate, start);

#[cfg(test)]
mod tests {
    use super::*;
    use kubescope_sdk::testing::ProbeContext;

    #[test]
    fn the_extension_adds_its_page() {
        let context = Arc::new(ProbeContext::new(
            "kubescope.aws",
            &["aws.read", "forward", "ui.page", "ui.window"],
        ));
        start(context.clone()).unwrap();
        assert_eq!(context.pages().len(), 1);
    }

    #[test]
    fn without_the_permission_for_pages_it_does_not_start() {
        let context = Arc::new(ProbeContext::new("kubescope.aws", &["aws.read"]));
        assert!(start(context).is_err());
    }

    #[test]
    fn the_page_stays_hidden_for_a_context_that_does_not_use_aws() {
        let context = Arc::new(ProbeContext::new("kubescope.aws", &["ui.page"]));
        let page = rds_page(context);
        assert!(!(page.visible.unwrap())());
    }
}
