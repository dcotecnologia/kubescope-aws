//! A port forward to a database through an EC2 instance with AWS Systems Manager: the
//! instances that can be used and the command that forwards.

use kubescope_sdk::context::AwsAccess;
use kubescope_sdk::errors::Access;
use kubescope_sdk::models::SsmTarget;
use serde_json::{Value, json};

fn words(command: &[&str]) -> Vec<String> {
    command.iter().map(|word| (*word).to_string()).collect()
}

fn text(item: &Value, key: &str) -> String {
    item.get(key)
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_string()
}

/// The EC2 instances of the account that Systems Manager can reach, the ones in the `vpc` of
/// a database first: the ones a port can be forwarded through.
pub fn targets(
    aws: &dyn AwsAccess,
    context: &str,
    vpc: &str,
    region: &str,
) -> Access<Vec<SsmTarget>> {
    let information = aws.run(
        context,
        &words(&["ssm", "describe-instance-information"]),
        region,
    )?;
    let online: Vec<String> = information
        .get("InstanceInformationList")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter(|item| {
            item.is_object()
                && item.get("PingStatus").and_then(Value::as_str) == Some("Online")
                && text(item, "InstanceId").starts_with("i-") // not a hybrid server
        })
        .map(|item| text(item, "InstanceId"))
        .collect();
    if online.is_empty() {
        return Ok(Vec::new());
    }
    let mut command = words(&["ec2", "describe-instances", "--instance-ids"]);
    command.extend(online);
    let reservations = aws.run(context, &command, region)?;
    let mut found = Vec::new();
    for reservation in reservations
        .get("Reservations")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        for item in reservation
            .get("Instances")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
        {
            let name = item
                .get("Tags")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .find(|tag| tag.get("Key").and_then(Value::as_str) == Some("Name"))
                .map(|tag| text(tag, "Value"))
                .unwrap_or_default();
            let here = text(item, "VpcId");
            found.push(SsmTarget {
                instance_id: text(item, "InstanceId"),
                name,
                same_vpc: !vpc.is_empty() && here == vpc,
                vpc: here,
            });
        }
    }
    found.sort_by(|a, b| {
        (!a.same_vpc, &a.name, &a.instance_id).cmp(&(!b.same_vpc, &b.name, &b.instance_id))
    });
    Ok(found)
}

/// The AWS CLI command that forwards a local port to a database (`host`, `remote`) through an
/// EC2 instance with AWS Systems Manager.
pub fn forward_arguments(
    instance: &str,
    host: &str,
    remote: u16,
    local: u16,
    region: &str,
    profile: &str,
) -> Vec<String> {
    let parameters = json!({
        "host": [host],
        "portNumber": [remote.to_string()],
        "localPortNumber": [local.to_string()],
    })
    .to_string();
    let mut command = words(&["aws", "ssm", "start-session", "--target"]);
    command.push(if instance.is_empty() {
        "<EC2-INSTANCE-ID>".into()
    } else {
        instance.into()
    });
    command.extend(words(&[
        "--document-name",
        "AWS-StartPortForwardingSessionToRemoteHost",
        "--parameters",
    ]));
    command.push(parameters);
    command.extend(words(&["--region", region]));
    if !profile.is_empty() {
        command.extend(words(&["--profile", profile]));
    }
    command
}

fn powershell_quote(argument: &str) -> String {
    let safe = !argument.is_empty()
        && argument
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || "_./:=@%+,-".contains(c));
    if safe {
        argument.to_string()
    } else {
        format!("'{}'", argument.replace('\'', "''"))
    }
}

/// One argument as `cmd` reads it (the rules of the C runtime for a command line).
fn cmd_quote(argument: &str) -> String {
    if !argument.is_empty() && !argument.contains([' ', '\t', '"']) {
        return argument.to_string();
    }
    let mut quoted = String::from("\"");
    let mut backslashes = 0;
    for c in argument.chars() {
        match c {
            '\\' => backslashes += 1,
            '"' => {
                quoted.push_str(&"\\".repeat(backslashes * 2 + 1));
                quoted.push('"');
                backslashes = 0;
            }
            _ => {
                quoted.push_str(&"\\".repeat(backslashes));
                quoted.push(c);
                backslashes = 0;
            }
        }
    }
    quoted.push_str(&"\\".repeat(backslashes * 2));
    quoted.push('"');
    quoted
}

/// The complete command, for the person to run in their own terminal, as (shell, command)
/// pairs: one for a POSIX shell, and on Windows one for PowerShell and one for cmd.
pub fn forward_commands(
    instance: &str,
    host: &str,
    remote: u16,
    local: u16,
    region: &str,
    profile: &str,
    windows: bool,
) -> Vec<(String, String)> {
    let arguments = forward_arguments(instance, host, remote, local, region, profile);
    if !windows {
        let line = shlex::try_join(arguments.iter().map(String::as_str)).unwrap_or_default();
        return vec![(String::new(), line)];
    }
    let powershell = arguments
        .iter()
        .map(|argument| powershell_quote(argument))
        .collect::<Vec<_>>()
        .join(" ");
    let cmd = arguments
        .iter()
        .map(|argument| cmd_quote(argument))
        .collect::<Vec<_>>()
        .join(" ");
    vec![("PowerShell".into(), powershell), ("cmd".into(), cmd)]
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rds::tests::Account;

    #[test]
    fn the_instances_a_forward_can_go_through_come_with_the_same_vpc_first() {
        let mut aws = Account::default();
        aws.answer(
            "ssm",
            "describe-instance-information",
            json!({"InstanceInformationList": [
                {"InstanceId": "i-aaa", "PingStatus": "Online"},
                {"InstanceId": "i-bbb", "PingStatus": "Online"},
                {"InstanceId": "i-off", "PingStatus": "ConnectionLost"},
                {"InstanceId": "mi-hybrid", "PingStatus": "Online"},
            ]}),
        );
        aws.answer(
            "ec2",
            "describe-instances",
            json!({"Reservations": [{"Instances": [
                {"InstanceId": "i-aaa", "VpcId": "vpc-2", "Tags": []},
                {"InstanceId": "i-bbb", "VpcId": "vpc-1",
                 "Tags": [{"Key": "Name", "Value": "bastion"}]},
            ]}]}),
        );
        let found = targets(&aws, "ctx", "vpc-1", "us-east-1").unwrap();
        let seen: Vec<(&str, &str, bool)> = found
            .iter()
            .map(|one| (&*one.instance_id, &*one.name, one.same_vpc))
            .collect();
        assert_eq!(seen, [("i-bbb", "bastion", true), ("i-aaa", "", false)]);
        assert_eq!(
            aws.asked.borrow()[1].1,
            [
                "ec2",
                "describe-instances",
                "--instance-ids",
                "i-aaa",
                "i-bbb"
            ]
        );
    }

    #[test]
    fn without_an_instance_that_is_online_nothing_more_is_asked() {
        let mut aws = Account::default();
        aws.answer("ssm", "describe-instance-information", json!({}));
        assert!(targets(&aws, "ctx", "vpc-1", "").unwrap().is_empty());
        assert_eq!(aws.asked.borrow().len(), 1);
    }

    #[test]
    fn the_forward_command_names_the_instance_the_database_and_the_ports() {
        let command =
            forward_arguments("i-0abc", "db.example.com", 5432, 15432, "us-east-1", "work");
        assert_eq!(
            command[..6],
            [
                "aws",
                "ssm",
                "start-session",
                "--target",
                "i-0abc",
                "--document-name"
            ]
        );
        assert!(command.contains(&"AWS-StartPortForwardingSessionToRemoteHost".to_string()));
        let at = command
            .iter()
            .position(|word| word == "--parameters")
            .unwrap();
        assert!(command[at + 1].contains(r#""portNumber":["5432"]"#));
        assert_eq!(command[command.len() - 2..], ["--profile", "work"]);
        assert!(!forward_arguments("i-1", "h", 1, 2, "r", "").contains(&"--profile".to_string()));
        assert!(
            forward_arguments("", "h", 1, 2, "r", "").contains(&"<EC2-INSTANCE-ID>".to_string())
        );
    }

    #[test]
    fn the_command_is_quoted_for_the_shell_of_the_system() {
        let posix = forward_commands("i-1", "h", 3306, 13306, "sa-east-1", "", false);
        assert_eq!(posix.len(), 1);
        assert!(posix[0].0.is_empty());
        assert!(posix[0].1.starts_with("aws ssm start-session --target i-1"));
        let windows: std::collections::BTreeMap<_, _> =
            forward_commands("i-1", "h", 3306, 13306, "sa-east-1", "my work", true)
                .into_iter()
                .collect();
        assert_eq!(windows.len(), 2);
        assert!(windows["PowerShell"].contains("'my work'"));
        assert!(windows["cmd"].contains("\"my work\""));
        assert!(windows["cmd"].contains("\\\"host\\\""));
    }
}
