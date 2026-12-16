use nestlet_rig::config::{Node, Runner};
use nestlet_rig::transport::ssh::{quote, remote_command};

#[test]
fn the_remote_command_quotes_what_the_node_config_contains() {
    assert_eq!(quote("it's"), r"'it'\''s'");
    let node = Node {
        name: "px".into(),
        ssh: Some("px".into()),
        cpus: 4,
        memory_mb: 8192,
        runners: vec![Runner::Go],
        env_file: "/opt/a b/env; rm -rf /".into(),
        workdir: "/opt/rig".into(),
    };
    assert_eq!(
        remote_command(&node),
        "'/opt/rig/bin/nestlet-rig' agent --workdir '/opt/rig' --env-file '/opt/a b/env; rm -rf /' --runners go"
    );
}
