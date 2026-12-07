#!/usr/bin/env python3
"""Provision a real-host Starlings Raft cluster for the chaos harness.

    python3 scripts/chaos/provision_cluster.py plan.json OUT_DIR

The plan names the hosts (see docs/CLUSTER_CHAOS.md). The script copies the
Linux binaries and the fault injector, creates each node's durable identity,
issues a Raft CA plus per-node server/client leaves and an operator principal
with openssl, writes /etc/starlings/config.toml on every host, starts all
voters together and writes OUT_DIR/hosts.json for STARLINGS_CHAOS_HOSTS.
Secrets (keys, token) stay in OUT_DIR with owner-only permissions.
"""

import hashlib
import json
import os
import secrets
import subprocess
import sys
import time
import uuid
from pathlib import Path

ROOT = Path(__file__).resolve().parent
UNIT = """[Unit]
Description=Starlings server (chaos cluster)
After=network-online.target

[Service]
EnvironmentFile=/etc/starlings/server.env
ExecStart=/usr/local/bin/starlings-server 0.0.0.0:{port}
Restart=no

[Install]
WantedBy=multi-user.target
"""


def run(args, **kwargs):
    return subprocess.run(args, check=True, **kwargs)


class Host:
    def __init__(self, plan, node):
        self.node = node
        ssh = plan["ssh"]
        self.target = f"{ssh['user']}@{node['ssh_host']}"
        self.base = ["-o", "BatchMode=yes", "-i", os.path.expanduser(ssh["key"])] + ssh.get("options", [])

    def sh(self, script, capture=False):
        result = run(["ssh", *self.base, self.target, script], capture_output=capture, text=True)
        return result.stdout if capture else None

    def put(self, local, remote):
        run(["scp", "-q", *self.base, str(local), f"{self.target}:{remote}"])


def openssl(*args):
    run(["openssl", *args], capture_output=True)


def der_sha256(pem_path):
    der = subprocess.run(
        ["openssl", "x509", "-in", str(pem_path), "-outform", "DER"],
        check=True, capture_output=True,
    ).stdout
    return hashlib.sha256(der).hexdigest()


def issue(out, ca, name, san, usage):
    key, csr, cert = out / f"{name}-key.pem", out / f"{name}.csr", out / f"{name}.pem"
    openssl("genpkey", "-algorithm", "EC", "-pkeyopt", "ec_paramgen_curve:P-256", "-out", str(key))
    openssl("req", "-new", "-key", str(key), "-subj", f"/CN={san or name}", "-out", str(csr))
    ext = out / f"{name}.ext"
    lines = [f"extendedKeyUsage={usage}", "basicConstraints=CA:FALSE"]
    if san:
        lines.append(f"subjectAltName=DNS:{san}")
    ext.write_text("\n".join(lines) + "\n")
    openssl("x509", "-req", "-in", str(csr), "-CA", str(ca / "ca.pem"), "-CAkey", str(ca / "ca-key.pem"),
            "-CAcreateserial", "-days", "30", "-extfile", str(ext), "-out", str(cert))
    os.chmod(key, 0o600)
    return cert, key


def principal_key(out):
    """Ed25519 PKCS#8 v2 (seed and public key), the form ring accepts."""
    v1 = out / "principal-v1.der"
    openssl("genpkey", "-algorithm", "ed25519", "-outform", "DER", "-out", str(v1))
    seed = v1.read_bytes()[-32:]
    spki = subprocess.run(["openssl", "pkey", "-inform", "DER", "-in", str(v1), "-pubout", "-outform", "DER"],
                          check=True, capture_output=True).stdout
    public = spki[-32:]
    v2 = bytes.fromhex("3053020101300506032b657004220420") + seed + bytes.fromhex("a123032100") + public
    path = out / "principal.pk8"
    path.write_bytes(v2)
    os.chmod(path, 0o600)
    v1.unlink()
    return path, public.hex()


def toml_string(value):
    return json.dumps(value)


def config_toml(plan, node, members, principal, cluster_id):
    voters = [n["raft_id"] for n in plan["nodes"] if n.get("voter", True)]
    raft_port = plan.get("raft_port", 8788)
    lines = [
        'data_dir = "/var/lib/starlings"',
        "",
        "[cluster_raft]",
        "enabled = true",
        f"bootstrap = {'true' if node.get('voter', True) else 'false'}",
        f"node_id = {node['raft_id']}",
        f"authority_cluster_id = {toml_string(cluster_id)}",
        'destination_authority = "online_quorum"',
        f"listen_addr = {toml_string(node['private_ip'] + ':' + str(raft_port))}",
        'cluster_name = "starlings-chaos"',
        f"voter_ids = {voters}",
        'server_certificate_path = "/etc/starlings/raft/server.pem"',
        'server_private_key_path = "/etc/starlings/raft/server-key.pem"',
        'client_certificate_path = "/etc/starlings/raft/client.pem"',
        'client_private_key_path = "/etc/starlings/raft/client-key.pem"',
        'peer_ca_path = "/etc/starlings/raft/ca.pem"',
        "heartbeat_interval_ms = 100",
        "election_timeout_min_ms = 600",
        "election_timeout_max_ms = 1200",
        "",
        "[[cluster_raft.authority_genesis_principals]]",
        f"principal_id = {toml_string(principal['id'])}",
        f"public_key = {toml_string(principal['public_key'])}",
        'kind = "operator"',
        'allowed_command_classes = ["membership", "ownership", "principal_admin", "transport_admin"]',
        "generation = 1",
        "revoked = false",
    ]
    for member in members:
        lines += ["", "[[cluster_raft.members]]"] + [f"{key} = {toml_string(value)}" for key, value in member.items()]
    return "\n".join(lines) + "\n"


def main():
    plan_path, out = Path(sys.argv[1]), Path(sys.argv[2])
    plan = json.loads(plan_path.read_text())
    out.mkdir(parents=True, exist_ok=True)
    os.chmod(out, 0o700)
    port = plan.get("application_port", 7443)
    token = secrets.token_hex(24)
    hosts = [Host(plan, node) for node in plan["nodes"]]

    for host in hosts:
        for local, remote in [(plan["binaries"]["server"], "/tmp/starlings-server"),
                              (plan["binaries"]["ctl"], "/tmp/starlingsctl"),
                              (ROOT / "starlings-chaos.sh", "/tmp/starlings-chaos")]:
            host.put(local, remote)
        unit = UNIT.format(port=port).replace("\n", "\\n")
        host.sh(
            "set -e; sudo install -m 755 /tmp/starlings-server /tmp/starlingsctl /usr/local/bin/;"
            " sudo install -m 755 /tmp/starlings-chaos /usr/local/bin/starlings-chaos;"
            " sudo mkdir -p /etc/starlings/raft /var/lib/starlings;"
            f" printf '{unit}' | sudo tee /etc/systemd/system/starlings-server.service >/dev/null;"
            f" printf 'STARLINGS_SERVER_TOKEN={token}\\nSTARLINGS_SERVER_ALLOW_INSECURE_REMOTE=1\\n"
            "STARLINGS_SERVER_CONFIG=/etc/starlings/config.toml\\n' | sudo tee /etc/starlings/server.env >/dev/null;"
            " sudo chmod 600 /etc/starlings/server.env;"
            " echo 'data_dir = \"/var/lib/starlings\"' | sudo tee /etc/starlings/config.toml >/dev/null;"
            " sudo systemctl daemon-reload; sudo systemctl restart starlings-server"
        )

    identities = {}
    for host in hosts:
        for _ in range(60):
            try:
                identities[host.node["raft_id"]] = json.loads(host.sh(
                    f"starlingsctl --addr 127.0.0.1:{port} --token {token} cluster identity", capture=True))
                break
            except subprocess.CalledProcessError:
                time.sleep(1)
        else:
            sys.exit(f"node {host.node['raft_id']} did not report its identity")
        host.sh("sudo systemctl stop starlings-server")

    ca = out / "raft-ca"
    ca.mkdir(exist_ok=True)
    openssl("req", "-x509", "-newkey", "ec", "-pkeyopt", "ec_paramgen_curve:P-256", "-nodes",
            "-keyout", str(ca / "ca-key.pem"), "-out", str(ca / "ca.pem"), "-days", "30",
            "-subj", "/CN=starlings-chaos-raft-ca", "-addext", "basicConstraints=critical,CA:TRUE",
            "-addext", "keyUsage=critical,keyCertSign,cRLSign,digitalSignature")
    members, leaves = [], {}
    for node in plan["nodes"]:
        raft_id, name = node["raft_id"], f"node-{node['raft_id']}.starlings.chaos"
        directory = out / f"node-{raft_id}"
        directory.mkdir(exist_ok=True)
        server = issue(directory, ca, "server", name, "serverAuth")
        client = issue(directory, ca, "client", None, "clientAuth")
        leaves[raft_id] = (server, client)
        identity = identities[raft_id]
        members.append({
            "node_id": raft_id,
            "application_node_id": identity["node_id"],
            "application_endpoint": f"{node['private_ip']}:{port}",
            "endpoint": f"{node['private_ip']}:{plan.get('raft_port', 8788)}",
            "server_name": name,
            "tls_certificate_sha256": der_sha256(server[0]),
            "tls_client_certificate_sha256": der_sha256(client[0]),
            "identity_public_key": identity["public_key"],
        })
    key_path, public_key = principal_key(out)
    principal = {"id": str(uuid.uuid4()), "public_key": public_key}
    cluster_id = str(uuid.uuid4())

    for host in hosts:
        raft_id = host.node["raft_id"]
        config = out / f"node-{raft_id}" / "config.toml"
        config.write_text(config_toml(plan, host.node, members, principal, cluster_id))
        (server, server_key), (client, client_key) = leaves[raft_id]
        for local, name in [(ca / "ca.pem", "ca.pem"), (server, "server.pem"), (server_key, "server-key.pem"),
                            (client, "client.pem"), (client_key, "client-key.pem"), (config, "config.toml")]:
            host.put(local, f"/tmp/{name}")
        host.sh(
            "set -e; cd /tmp; sudo install -m 644 ca.pem server.pem client.pem /etc/starlings/raft/;"
            " sudo install -m 600 server-key.pem client-key.pem /etc/starlings/raft/;"
            " sudo install -m 644 config.toml /etc/starlings/config.toml;"
            " rm -f server-key.pem client-key.pem"
        )
    for host in hosts:
        host.sh("sudo systemctl restart starlings-server")

    hosts_file = {
        "token": token,
        "principal": {"cluster_id": cluster_id, "id": principal["id"], "generation": 1, "key": str(key_path.resolve())},
        "ssh": {"user": plan["ssh"]["user"], "key": os.path.expanduser(plan["ssh"]["key"]),
                "options": plan["ssh"].get("options", [])},
        "peer_ca_sha256": [der_sha256(ca / "ca.pem")],
        "nodes": [{
            "raft_id": node["raft_id"],
            "address": f"{node['private_ip']}:{port}",
            "application_node_id": identities[node["raft_id"]]["node_id"],
            "voter": node.get("voter", True),
            "ssh_host": node["ssh_host"],
            "raft_ip": node["private_ip"],
        } for node in plan["nodes"]],
    }
    path = out / "hosts.json"
    path.write_text(json.dumps(hosts_file, indent=2) + "\n")
    os.chmod(path, 0o600)
    print(f"wrote {path}; run: STARLINGS_CHAOS_HOSTS={path.resolve()} cargo test -p integration-tests cluster_chaos")


if __name__ == "__main__":
    main()
