//! AWS Resources as an extension: its page in the side menu. Ported from
//! `kubescope.aws.extension`.
//!
//! `activate` is what the app calls when it runs the extension. The page shows only for a
//! context that works with AWS, and it is a table of the RDS instances of the account: the
//! app draws it, reads its rows when it opens and shows the details of a row.

use std::any::Any;
use std::sync::Arc;

use kubescope_sdk::context::Context;
use kubescope_sdk::contributions::{Factory, PageSpec};
use kubescope_sdk::ui::{RowAction, TablePage, TableRow};

use crate::rds;

/// The columns of the table of instances.
const COLUMNS: [&str; 10] = [
    "NAME", "ENGINE", "VERSION", "CLASS", "STATUS", "STORAGE", "MULTI-AZ", "REGION", "ACCOUNT",
    "ENDPOINT",
];

fn no_context() -> String {
    "Choose a cluster context first".to_string()
}

/// The table of the RDS instances of the account of the context in use.
fn instances_table(context: Arc<dyn Context>) -> TablePage {
    let reader = context.clone();
    let first = context.clone();
    let acting = context.clone();
    let opener = context;
    TablePage {
        columns: COLUMNS.iter().map(|name| (*name).to_string()).collect(),
        regions: first.aws().map(|aws| aws.regions()).unwrap_or_default(),
        first_region: Some(Arc::new(move || {
            let aws = first.aws().ok();
            let name = first.current_context();
            aws.zip(name)
                .and_then(|(aws, name)| aws.scope(&name).ok())
                .map(|scope| scope.region)
                .unwrap_or_default()
        })),
        widths: vec![300, 100, 80, 120, 100, 90, 90, 100, 150],
        load: Arc::new(move |region| {
            let name = reader.current_context().ok_or_else(no_context)?;
            let aws = reader.aws().map_err(|error| error.to_string())?;
            let found = rds::instances(aws, &name, region).map_err(|error| error.to_string())?;
            Ok(found
                .into_iter()
                .map(|one| TableRow {
                    key: one.identifier.clone(),
                    cells: vec![
                        one.identifier,
                        one.engine,
                        one.version,
                        one.size,
                        one.status,
                        format!("{} GiB", one.storage),
                        if one.multi_az { "Yes" } else { "No" }.to_string(),
                        one.region,
                        one.account,
                        if one.endpoint.is_empty() {
                            String::new()
                        } else {
                            format!("{}:{}", one.endpoint, one.port)
                        },
                    ],
                })
                .collect())
        }),
        actions: vec![RowAction {
            id: "logs".into(),
            label: "Logs".into(),
        }],
        act: Some(Arc::new(move |action, key, region| {
            let name = acting.current_context().ok_or_else(no_context)?;
            let aws = acting.aws().map_err(|error| error.to_string())?;
            match action {
                "logs" => {
                    // the log file written last, as the original offers it first
                    let files =
                        rds::log_files(aws, &name, key, region).map_err(|e| e.to_string())?;
                    let file = files
                        .first()
                        .ok_or_else(|| "This instance has no log files".to_string())?;
                    let text =
                        rds::log(aws, &name, key, &file.name, region).map_err(|e| e.to_string())?;
                    Ok((format!("RDS log: {key} · {}", file.name), text))
                }
                other => Err(format!("There is no action {other}")),
            }
        })),
        details: Some(Arc::new(move |key, region| {
            let name = opener.current_context().ok_or_else(no_context)?;
            let aws = opener.aws().map_err(|error| error.to_string())?;
            let document =
                rds::details(aws, &name, key, region).map_err(|error| error.to_string())?;
            serde_json::to_string_pretty(&document).map_err(|error| error.to_string())
        })),
    }
}

/// The page of the RDS instances, as the side menu lists it.
fn rds_page(context: Arc<dyn Context>) -> PageSpec {
    let for_factory = instances_table(context.clone());
    let factory: Factory =
        Arc::new(move |_: &mut dyn Any| Box::new(for_factory.clone()) as Box<dyn Any>);
    let maker = context.clone();
    PageSpec {
        section: "AWS".into(),
        group: "RDS".into(),
        title: "Instances".into(),
        factory,
        table: Some(Arc::new(move || instances_table(maker.clone()))),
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

    #[test]
    fn the_page_is_a_table_that_asks_for_a_context() {
        let context = Arc::new(ProbeContext::new("kubescope.aws", &["aws.read"]));
        let page = rds_page(context);
        let mut parent = ();
        let made = (page.factory)(&mut parent);
        let table = made.downcast::<TablePage>().unwrap();
        assert_eq!(table.columns.len(), COLUMNS.len());
        assert_eq!(
            (table.load)("").unwrap_err(),
            "Choose a cluster context first"
        );
    }
}
