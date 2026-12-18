//! What is read of Amazon RDS, through the AWS account of a cluster context.

use kubescope_sdk::context::AwsAccess;
use kubescope_sdk::errors::{Access, ClusterError};
use kubescope_sdk::models::{RdsInstance, RdsLogFile};
use serde_json::Value;

/// What is read of the end of a log file, in lines.
pub const LOG_LINES: usize = 1000;

fn words(command: &[&str]) -> Vec<String> {
    command.iter().map(|word| (*word).to_string()).collect()
}

fn text(item: &Value, key: &str) -> String {
    item.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

fn number(value: Option<&Value>) -> i64 {
    value.and_then(Value::as_i64).unwrap_or(0)
}

fn objects<'a>(document: &'a Value, key: &str) -> Vec<&'a Value> {
    document
        .get(key)
        .and_then(Value::as_array)
        .map(|items| items.iter().filter(|item| item.is_object()).collect())
        .unwrap_or_default()
}

/// The RDS instances of the account of an EKS context in a region (the one of the context
/// unless another is given), by identifier.
pub fn instances(aws: &dyn AwsAccess, context: &str, region: &str) -> Access<Vec<RdsInstance>> {
    let scope = aws.scope(context)?;
    let region = if region.is_empty() {
        scope.region.clone()
    } else {
        region.to_string()
    };
    let document = aws.run(context, &words(&["rds", "describe-db-instances"]), &region)?;
    let mut found: Vec<RdsInstance> = objects(&document, "DBInstances")
        .into_iter()
        .map(|item| {
            let endpoint = item.get("Endpoint").filter(|value| value.is_object());
            let group = item.get("DBSubnetGroup").filter(|value| value.is_object());
            RdsInstance {
                account: scope.account.clone(),
                region: region.clone(),
                identifier: text(item, "DBInstanceIdentifier"),
                engine: text(item, "Engine"),
                version: text(item, "EngineVersion"),
                size: text(item, "DBInstanceClass"),
                status: text(item, "DBInstanceStatus"),
                storage: number(item.get("AllocatedStorage")),
                multi_az: item.get("MultiAZ") == Some(&Value::Bool(true)),
                endpoint: endpoint.map(|e| text(e, "Address")).unwrap_or_default(),
                port: number(endpoint.and_then(|e| e.get("Port"))),
                profile: scope.profile.clone(),
                vpc: group.map(|g| text(g, "VpcId")).unwrap_or_default(),
            }
        })
        .collect();
    found.sort_by(|a, b| a.identifier.cmp(&b.identifier));
    Ok(found)
}

/// Everything `aws rds describe-db-instances` says about one instance.
pub fn details(
    aws: &dyn AwsAccess,
    context: &str,
    identifier: &str,
    region: &str,
) -> Access<Value> {
    let command = words(&[
        "rds",
        "describe-db-instances",
        "--db-instance-identifier",
        identifier,
    ]);
    let document = aws.run(context, &command, region)?;
    objects(&document, "DBInstances")
        .into_iter()
        .next()
        .cloned()
        .ok_or_else(|| ClusterError(format!("RDS instance {identifier} was not found")).into())
}

/// The log files of an instance, the one written last first.
pub fn log_files(
    aws: &dyn AwsAccess,
    context: &str,
    identifier: &str,
    region: &str,
) -> Access<Vec<RdsLogFile>> {
    let command = words(&[
        "rds",
        "describe-db-log-files",
        "--db-instance-identifier",
        identifier,
    ]);
    let document = aws.run(context, &command, region)?;
    let mut files: Vec<RdsLogFile> = objects(&document, "DescribeDBLogFiles")
        .into_iter()
        .filter(|item| {
            item.get("LogFileName")
                .and_then(Value::as_str)
                .is_some_and(|name| !name.is_empty())
        })
        .map(|item| RdsLogFile {
            name: text(item, "LogFileName"),
            size: number(item.get("Size")),
            written: number(item.get("LastWritten")),
        })
        .collect();
    files.sort_by(|a, b| (-a.written, &a.name).cmp(&(-b.written, &b.name)));
    Ok(files)
}

/// The last lines of a log file of an instance.
pub fn log(
    aws: &dyn AwsAccess,
    context: &str,
    identifier: &str,
    name: &str,
    region: &str,
) -> Access<String> {
    let mut command = words(&[
        "rds",
        "download-db-log-file-portion",
        "--db-instance-identifier",
        identifier,
        "--log-file-name",
        name,
        "--number-of-lines",
    ]);
    command.push(LOG_LINES.to_string());
    command.push("--no-paginate".into());
    let document = aws.run(context, &command, region)?;
    Ok(text(&document, "LogFileData"))
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use kubescope_sdk::context::AwsScope;
    use serde_json::json;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    /// One command an account was asked: the context, the words and the region.
    pub(crate) type Asked = (String, Vec<String>, String);

    /// An AWS account that answers what the test put in it and remembers what was asked.
    #[derive(Default)]
    pub(crate) struct Account {
        pub answers: BTreeMap<(String, String), Value>,
        pub asked: RefCell<Vec<Asked>>,
    }

    impl Account {
        pub fn answer(&mut self, service: &str, verb: &str, document: Value) {
            self.answers.insert((service.into(), verb.into()), document);
        }
    }

    impl AwsAccess for Account {
        fn uses_aws(&self, _: Option<&str>) -> Access<bool> {
            Ok(true)
        }
        fn scope(&self, _: &str) -> Access<AwsScope> {
            Ok(AwsScope {
                region: "us-east-1".into(),
                profile: "work".into(),
                account: "123456789012".into(),
            })
        }
        fn regions(&self) -> Vec<String> {
            vec!["us-east-1".into()]
        }
        fn run(&self, context: &str, command: &[String], region: &str) -> Access<Value> {
            self.asked
                .borrow_mut()
                .push((context.into(), command.to_vec(), region.into()));
            Ok(self
                .answers
                .get(&(command[0].clone(), command[1].clone()))
                .cloned()
                .unwrap_or_else(|| json!({})))
        }
    }

    pub(crate) fn database() -> Value {
        json!({
            "DBInstanceIdentifier": "orders",
            "Engine": "postgres",
            "EngineVersion": "15.4",
            "DBInstanceClass": "db.t3.micro",
            "DBInstanceStatus": "available",
            "AllocatedStorage": 20,
            "MultiAZ": true,
            "Endpoint": {"Address": "orders.example.com", "Port": 5432},
            "DBSubnetGroup": {"VpcId": "vpc-1"},
        })
    }

    #[test]
    fn the_instances_of_the_account_in_a_region_are_read() {
        let mut aws = Account::default();
        let mut zeta = database();
        zeta["DBInstanceIdentifier"] = json!("zeta");
        aws.answer(
            "rds",
            "describe-db-instances",
            json!({"DBInstances": [zeta, database(), "not an instance", {"DBInstanceIdentifier": "bare"}]}),
        );
        let found = instances(&aws, "ctx", "sa-east-1").unwrap();
        let names: Vec<&str> = found.iter().map(|one| one.identifier.as_str()).collect();
        assert_eq!(names, ["bare", "orders", "zeta"]);
        let orders = &found[1];
        assert_eq!(
            (&*orders.engine, &*orders.version, &*orders.size),
            ("postgres", "15.4", "db.t3.micro")
        );
        assert_eq!(
            (orders.storage, orders.multi_az, orders.port),
            (20, true, 5432)
        );
        assert_eq!(
            (&*orders.endpoint, &*orders.vpc),
            ("orders.example.com", "vpc-1")
        );
        assert_eq!(
            (&*orders.account, &*orders.profile, &*orders.region),
            ("123456789012", "work", "sa-east-1")
        );
        assert!(found[0].endpoint.is_empty() && found[0].storage == 0 && !found[0].multi_az);
        assert_eq!(
            *aws.asked.borrow(),
            [(
                "ctx".to_string(),
                vec!["rds".to_string(), "describe-db-instances".to_string()],
                "sa-east-1".to_string()
            )]
        );
    }

    #[test]
    fn without_a_region_the_one_of_the_context_is_used() {
        let mut aws = Account::default();
        aws.answer(
            "rds",
            "describe-db-instances",
            json!({"DBInstances": [database()]}),
        );
        assert_eq!(instances(&aws, "ctx", "").unwrap()[0].region, "us-east-1");
    }

    #[test]
    fn the_details_are_what_the_cli_says_about_one_instance() {
        let mut aws = Account::default();
        aws.answer(
            "rds",
            "describe-db-instances",
            json!({"DBInstances": [database()]}),
        );
        assert_eq!(
            details(&aws, "ctx", "orders", "us-east-1").unwrap(),
            database()
        );
        let asked = aws.asked.borrow();
        let command = &asked[0].1;
        assert_eq!(
            command[command.len() - 2..],
            ["--db-instance-identifier", "orders"]
        );
    }

    #[test]
    fn an_instance_that_is_not_there_is_not_found() {
        let aws = Account::default();
        let error = details(&aws, "ctx", "ghost", "").unwrap_err();
        assert!(error.to_string().contains("was not found"));
    }

    #[test]
    fn the_log_files_come_with_the_last_written_first() {
        let mut aws = Account::default();
        aws.answer(
            "rds",
            "describe-db-log-files",
            json!({"DescribeDBLogFiles": [
                {"LogFileName": "old.log", "Size": 10, "LastWritten": 1},
                {"LogFileName": "new.log", "Size": 20, "LastWritten": 5},
                {"Size": 1},
                "x",
                {"LogFileName": "odd.log", "Size": "big", "LastWritten": null},
            ]}),
        );
        let files = log_files(&aws, "ctx", "orders", "").unwrap();
        let names: Vec<&str> = files.iter().map(|one| one.name.as_str()).collect();
        assert_eq!(names, ["new.log", "old.log", "odd.log"]);
        assert_eq!((files[2].size, files[2].written), (0, 0));
    }

    #[test]
    fn a_log_is_the_end_of_the_file() {
        let mut aws = Account::default();
        aws.answer(
            "rds",
            "download-db-log-file-portion",
            json!({"LogFileData": "line\n"}),
        );
        assert_eq!(
            log(&aws, "ctx", "orders", "error.log", "us-east-1").unwrap(),
            "line\n"
        );
        {
            let asked = aws.asked.borrow();
            let command = &asked[0].1;
            let at = command
                .iter()
                .position(|word| word == "--number-of-lines")
                .unwrap();
            assert_eq!(command[at + 1], LOG_LINES.to_string());
            assert_eq!(command[..2], ["rds", "download-db-log-file-portion"]);
        }
        aws.answer("rds", "download-db-log-file-portion", json!({}));
        assert_eq!(log(&aws, "ctx", "orders", "x", "").unwrap(), "");
    }
}
