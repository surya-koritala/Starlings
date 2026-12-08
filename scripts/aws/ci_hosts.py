#!/usr/bin/env python3
"""AWS hosts for Starlings CI: the labelled self-hosted GitHub runners, the GPU host that
serves Ollama and vLLM for live-provider qualification, and the S3 Object Lock bucket.

    python3 scripts/aws/ci_hosts.py up capacity|model|external-data|destructive-storage|providers
    python3 scripts/aws/ci_hosts.py start|stop|down NAME
    python3 scripts/aws/ci_hosts.py status

Everything is found again by tag (Project=starlings-ci, Role=<name>); no local state is needed
except the provider host's secrets, kept 0600 in ~/.starlings-ci/. Secret values are written to
GitHub environment secrets with `gh secret set` and are never printed. Uses the `aws` and `gh`
CLIs (profile from STARLINGS_AWS_PROFILE, default `glyd`; region STARLINGS_AWS_REGION, default
us-east-1). Runner hosts stay registered while stopped; `stop` them when idle and `start` them
before a dispatch.
"""
import argparse
import json
import os
import secrets
import shlex
import subprocess
import sys
from pathlib import Path

REPO = os.environ.get("STARLINGS_REPO", "surya-koritala/Starlings")
PROFILE = os.environ.get("STARLINGS_AWS_PROFILE", "glyd")
REGION = os.environ.get("STARLINGS_AWS_REGION", "us-east-1")
PROJECT = "starlings-ci"
STATE = Path(os.environ.get("STARLINGS_CI_STATE", Path.home() / ".starlings-ci"))
UBUNTU = "/aws/service/canonical/ubuntu/server/24.04/stable/current/amd64/hvm/ebs-gp3/ami-id"
DLAMI = "/aws/service/deeplearning/ami/x86_64/base-oss-nvidia-driver-gpu-ubuntu-22.04/latest/ami-id"
RUST = "1.97.1"
# On-demand USD/hour, us-east-1, for the status line only (not a bill).
PRICE = {"t3.medium": 0.042, "c7i.xlarge": 0.179, "c7i.8xlarge": 1.428, "c7i.16xlarge": 2.856, "c7i.2xlarge": 0.357, "c7i.xlarge": 0.179, "t3.large": 0.083, "g6.xlarge": 0.805, "g6e.xlarge": 1.861}

# Pinned provider models (recorded in docs/PROVIDER_MATRIX.md once the host has served them).
OLLAMA_MODEL = "qwen2.5:7b"
VLLM_MODEL = "Qwen/Qwen2.5-3B-Instruct"
VLLM_IMAGE = "vllm/vllm-openai:latest"
# On-device GGUF (llama architecture: the Candle decoder loads quantized_llama weights).
GGUF_URL = ("https://huggingface.co/bartowski/Meta-Llama-3.1-8B-Instruct-GGUF/resolve/main/"
            "Meta-Llama-3.1-8B-Instruct-Q4_K_M.gguf")
TOKENIZER_URL = "https://huggingface.co/NousResearch/Meta-Llama-3.1-8B-Instruct/resolve/main/tokenizer.json"

HOSTS = {
    "capacity": {"type": "c7i.2xlarge", "disk": 300, "label": "starlings-capacity"},
    "model": {"type": "c7i.2xlarge", "disk": 100, "label": "starlings-model"},
    "external-data": {"type": "t3.large", "disk": 60, "label": "starlings-external-data"},
    # Controller of the storage faults; it survives them and drives the separate victim below.
    "destructive-storage": {"type": "t3.medium", "disk": 40, "label": "starlings-destructive-storage",
                            "profile": "starlings-ci-storage-controller"},
    "storage-victim": {"type": "c7i.xlarge", "disk": 40, "data_disk": 20, "profile": "starlings-ci-storage-victim",
                       "ami": "/aws/service/canonical/ubuntu/server/22.04/stable/current/amd64/hvm/ebs-gp2/ami-id"},
    "providers": {"type": "g6e.xlarge", "disk": 150, "gpu": True, "public_web": True},
    # Remote build/test box for branches (not a runner): SSH from the operator's address only.
    "build": {"type": "c7i.16xlarge", "disk": 800, "ssh": True},
}


class Fail(Exception):
    pass


def run(cmd, capture=True, check=True, input=None):
    p = subprocess.run(cmd, capture_output=capture, text=True, input=input)
    if check and p.returncode:
        raise Fail(f"{cmd[0]} {cmd[1] if len(cmd) > 1 else ''} failed: {(p.stderr or '').strip()[:400]}")
    return (p.stdout or "").strip()


def aws(*args, query=None):
    cmd = ["aws", *args, "--profile", PROFILE, "--region", REGION, "--output", "json"]
    if query:
        cmd += ["--query", query]
    out = run(cmd)
    return json.loads(out) if out else None


def gh(*args):
    return run(["gh", *args])


def tags(role):
    return [{"Key": "Project", "Value": PROJECT}, {"Key": "Role", "Value": role},
            {"Key": "Name", "Value": f"{PROJECT}-{role}"}]


def instances(role=None, states=("pending", "running", "stopping", "stopped")):
    f = [f"Name=tag:Project,Values={PROJECT}", f"Name=instance-state-name,Values={','.join(states)}"]
    if role:
        f.append(f"Name=tag:Role,Values={role}")
    res = aws("ec2", "describe-instances", "--filters", *f) or {}
    return [i for r in res.get("Reservations", []) for i in r["Instances"]]


def security_group():
    vpc = aws("ec2", "describe-vpcs", "--filters", "Name=isDefault,Values=true", query="Vpcs[0].VpcId")
    found = aws("ec2", "describe-security-groups", "--filters", f"Name=group-name,Values={PROJECT}",
                f"Name=vpc-id,Values={vpc}", query="SecurityGroups[0].GroupId")
    if found:
        return found
    sg = aws("ec2", "create-security-group", "--group-name", PROJECT, "--vpc-id", vpc, "--description",
             "Starlings CI hosts - outbound only",
             query="GroupId")
    aws("ec2", "create-tags", "--resources", sg, "--tags", json.dumps(tags("security-group")))
    return sg


def web_group():
    """Ports 80 (ACME challenge) and 443 for the provider host only."""
    vpc = aws("ec2", "describe-vpcs", "--filters", "Name=isDefault,Values=true", query="Vpcs[0].VpcId")
    name = f"{PROJECT}-web"
    found = aws("ec2", "describe-security-groups", "--filters", f"Name=group-name,Values={name}",
                f"Name=vpc-id,Values={vpc}", query="SecurityGroups[0].GroupId")
    if found:
        return found
    sg = aws("ec2", "create-security-group", "--group-name", name, "--vpc-id", vpc,
             "--description", "Starlings CI provider host - HTTPS and ACME HTTP challenge", query="GroupId")
    for port in (80, 443):
        aws("ec2", "authorize-security-group-ingress", "--group-id", sg, "--protocol", "tcp",
            "--port", str(port), "--cidr", "0.0.0.0/0")
    aws("ec2", "create-tags", "--resources", sg, "--tags", json.dumps(tags("web-group")))
    return sg


def ssh_group():
    """SSH from this operator machine's public address only, for the build box and the provider host."""
    vpc = aws("ec2", "describe-vpcs", "--filters", "Name=isDefault,Values=true", query="Vpcs[0].VpcId")
    name = f"{PROJECT}-ssh"
    sg = aws("ec2", "describe-security-groups", "--filters", f"Name=group-name,Values={name}",
             f"Name=vpc-id,Values={vpc}", query="SecurityGroups[0].GroupId")
    if not sg:
        sg = aws("ec2", "create-security-group", "--group-name", name, "--vpc-id", vpc,
                 "--description", "Starlings CI build box - SSH from the operator address only", query="GroupId")
        aws("ec2", "create-tags", "--resources", sg, "--tags", json.dumps(tags("ssh-group")))
    ip = run(["curl", "-fsS", "-m", "10", "https://checkip.amazonaws.com"])
    rules = aws("ec2", "describe-security-groups", "--group-ids", sg, query="SecurityGroups[0].IpPermissions") or []
    if not any(r.get("CidrIp") == f"{ip}/32" for p in rules for r in p.get("IpRanges", [])):
        aws("ec2", "authorize-security-group-ingress", "--group-id", sg, "--protocol", "tcp", "--port", "22",
            "--cidr", f"{ip}/32")
    return sg


IDLE_MINUTES = 30
IDLE_GUARD = r"""
# Stop this instance after IDLE_MINUTES with no work, checked every 5 minutes.
cat > /usr/local/sbin/ci-idle-stop <<'GUARD'
#!/bin/bash
state=/run/ci-idle-since limit=$((IDLE_MINUTES * 60)) now=$(date +%s)
busy() {
  pgrep '^(cargo|rustc|rsync|Runner\.Worker|starlings.*|pytest|apt-get|dpkg)$' >/dev/null && return 0
  pgrep -f 'run_experiment\.py' >/dev/null && return 0
  awk '{exit !($1 >= 0.5)}' /proc/loadavg && return 0
  if command -v nvidia-smi >/dev/null; then
    [ "$(nvidia-smi --query-gpu=utilization.gpu --format=csv,noheader,nounits | sort -n | tail -1)" -gt 5 ] && return 0
  fi
  return 1
}
if busy || [ ! -f "$state" ]; then echo "$now" > "$state"; exit 0; fi
if (( now - $(cat "$state") >= limit )); then shutdown -h now "idle for IDLE_MINUTES minutes"; fi
GUARD
sed -i "s/IDLE_MINUTES/__MINUTES__/g" /usr/local/sbin/ci-idle-stop
chmod 755 /usr/local/sbin/ci-idle-stop
printf '[Service]\nType=oneshot\nExecStart=/usr/local/sbin/ci-idle-stop\n' > /etc/systemd/system/ci-idle-stop.service
printf '[Timer]\nOnBootSec=5min\nOnUnitActiveSec=5min\n[Install]\nWantedBy=timers.target\n' > /etc/systemd/system/ci-idle-stop.timer
systemctl daemon-reload
systemctl enable --now ci-idle-stop.timer
""".replace("__MINUTES__", str(IDLE_MINUTES))


def build_setup():
    return base_setup() + f"""
apt-get install -y -q docker.io clang lld rsync
usermod -aG docker ubuntu
sudo -u ubuntu bash -lc 'curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain {RUST} -c clippy,rustfmt,llvm-tools-preview'
touch /var/lib/starlings-ci-ready
"""


def base_setup():
    return r"""#!/bin/bash
set -euxo pipefail
exec > /var/log/starlings-ci-setup.log 2>&1
export DEBIAN_FRONTEND=noninteractive HOME=/root
apt-get update -q
apt-get install -y -q build-essential pkg-config libssl-dev git jq curl unzip python3 python3-venv \
  bubblewrap uidmap libdbus-1-dev ca-certificates gnupg
mkdir -p -m 755 /etc/apt/keyrings
curl -fsSL https://cli.github.com/packages/githubcli-archive-keyring.gpg -o /etc/apt/keyrings/githubcli.gpg
chmod go+r /etc/apt/keyrings/githubcli.gpg
echo "deb [arch=amd64 signed-by=/etc/apt/keyrings/githubcli.gpg] https://cli.github.com/packages stable main" \
  > /etc/apt/sources.list.d/github-cli.list
apt-get update -q && apt-get install -y -q gh
# The native process sandbox (bubblewrap) needs unprivileged user namespaces, which Ubuntu 24.04's
# AppArmor default blocks; these are dedicated CI hosts.
echo kernel.apparmor_restrict_unprivileged_userns=0 > /etc/sysctl.d/60-starlings-userns.conf
sysctl -q --system || true
"""


def runner_setup(role, label, token, version, extra=""):
    name = f"starlings-{role}-1"
    q = shlex.quote
    return base_setup() + f"""
apt-get install -y -q docker.io
id runner || useradd -m -s /bin/bash runner
usermod -aG docker runner
sudo -u runner bash -lc 'curl -sSf https://sh.rustup.rs | sh -s -- -y --profile minimal --default-toolchain {RUST} -c clippy,rustfmt,llvm-tools-preview'
{extra}
mkdir -p /home/runner/actions-runner && cd /home/runner/actions-runner
curl -fsSL https://github.com/actions/runner/releases/download/v{version}/actions-runner-linux-x64-{version}.tar.gz | tar xz
chown -R runner:runner /home/runner/actions-runner
./bin/installdependencies.sh || true
sudo -u runner ./config.sh --unattended --replace --url https://github.com/{REPO} --token {q(token)} \
  --name {name} --labels {label} --work _work
./svc.sh install runner
# The capacity profiles open many sandboxes at once; the systemd default of 1024 open files is too low.
mkdir -p "/etc/systemd/system/$(cat .service).d"
printf '[Service]\nLimitNOFILE=65536\n' > "/etc/systemd/system/$(cat .service).d/nofile.conf"
systemctl daemon-reload
./svc.sh start
"""


def model_setup():
    """The on-device GGUF and tokenizer, outside any workspace, readable by the runner only."""
    return f"""
install -d -o runner -g runner -m 700 /opt/starlings-models
sudo -u runner curl -fsSL -o /opt/starlings-models/model.gguf {GGUF_URL}
sudo -u runner curl -fsSL -o /opt/starlings-models/tokenizer.json {TOKENIZER_URL}
sha256sum /opt/starlings-models/* > /opt/starlings-models/SHA256SUMS
chown runner:runner /opt/starlings-models/SHA256SUMS
"""


def providers_setup(host, token, vllm_key):
    return base_setup() + f"""
curl -fsSL https://ollama.com/install.sh | sh
mkdir -p /etc/systemd/system/ollama.service.d
printf '[Service]\nEnvironment=OLLAMA_KEEP_ALIVE=-1\nEnvironment=OLLAMA_CONTEXT_LENGTH=32768\nEnvironment=OLLAMA_MAX_LOADED_MODELS=3\n' > /etc/systemd/system/ollama.service.d/keepalive.conf
systemctl daemon-reload
systemctl enable --now ollama
for i in $(seq 1 30); do curl -fs http://127.0.0.1:11434/api/tags && break; sleep 2; done
ollama pull {OLLAMA_MODEL}
curl -fs http://127.0.0.1:11434/api/generate -d '{{"model":"{OLLAMA_MODEL}","prompt":"hi","stream":false}}' > /dev/null
mkdir -p /opt/hf
docker run -d --name vllm --restart unless-stopped --gpus all -p 127.0.0.1:8000:8000 -v /opt/hf:/root/.cache/huggingface \
  {VLLM_IMAGE} --model {VLLM_MODEL} --api-key {shlex.quote(vllm_key)} --gpu-memory-utilization 0.45 \
  --max-model-len 32768 --enable-auto-tool-choice --tool-call-parser hermes
apt-get install -y -q debian-keyring debian-archive-keyring apt-transport-https
curl -1sLf https://dl.cloudsmith.io/public/caddy/stable/gpg.key | gpg --dearmor -o /usr/share/keyrings/caddy-stable-archive-keyring.gpg
curl -1sLf https://dl.cloudsmith.io/public/caddy/stable/debian.deb.txt > /etc/apt/sources.list.d/caddy-stable.list
apt-get update -q && apt-get install -y -q caddy
cat > /etc/caddy/Caddyfile <<'EOF'
{host} {{
  handle_path /{token}/ollama/* {{
    reverse_proxy 127.0.0.1:11434 {{
      header_up Host 127.0.0.1:11434
    }}
  }}
  handle_path /{token}/vllm/* {{
    reverse_proxy 127.0.0.1:8000
  }}
  respond 404
}}
EOF
systemctl restart caddy
"""


def provider_secrets():
    """Path token and vLLM key, created once and reused across restarts."""
    STATE.mkdir(mode=0o700, exist_ok=True)
    f = STATE / "providers.json"
    if f.exists():
        return json.loads(f.read_text())
    s = {"token": secrets.token_urlsafe(24), "vllm_key": secrets.token_urlsafe(32)}
    f.write_text(json.dumps(s))
    f.chmod(0o600)
    return s


STORAGE = Path(__file__).resolve().parent / "storage"
BUCKET = "starlings-ci-qualification-908494155939"


def ensure_profile(name, policy_file):
    """Role + instance profile for EC2, with one inline policy; idempotent."""
    policy = (STORAGE / policy_file).read_text().replace("@BUCKET@", BUCKET)
    if run(["aws", "iam", "get-role", "--role-name", name, "--profile", PROFILE], check=False) == "":
        aws("iam", "create-role", "--role-name", name, "--assume-role-policy-document",
            f"file://{STORAGE / 'ec2-trust.json'}", "--tags", json.dumps(tags(name)[:2]))
    aws("iam", "put-role-policy", "--role-name", name, "--policy-name", "starlings-ci", "--policy-document", policy)
    if run(["aws", "iam", "get-instance-profile", "--instance-profile-name", name, "--profile", PROFILE],
           check=False) == "":
        aws("iam", "create-instance-profile", "--instance-profile-name", name)
        aws("iam", "add-role-to-instance-profile", "--instance-profile-name", name, "--role-name", name)
        import time
        time.sleep(15)  # a new instance profile is not usable by RunInstances at once


def victim_group():
    """SSH to the victim only from hosts in the starlings-ci group (the controller)."""
    vpc = aws("ec2", "describe-vpcs", "--filters", "Name=isDefault,Values=true", query="Vpcs[0].VpcId")
    name = f"{PROJECT}-storage-victim"
    sg = aws("ec2", "describe-security-groups", "--filters", f"Name=group-name,Values={name}",
             f"Name=vpc-id,Values={vpc}", query="SecurityGroups[0].GroupId")
    if not sg:
        sg = aws("ec2", "create-security-group", "--group-name", name, "--vpc-id", vpc,
                 "--description", "Starlings CI storage victim - SSH from the controller group only", query="GroupId")
        aws("ec2", "authorize-security-group-ingress", "--group-id", sg, "--protocol", "tcp", "--port", "22",
            "--source-group", security_group())
        aws("ec2", "create-tags", "--resources", sg, "--tags", json.dumps(tags("storage-victim-group")))
    return sg


def storage_key():
    """Controller-to-victim SSH key, kept 0600 on the operator machine."""
    STATE.mkdir(mode=0o700, exist_ok=True)
    key = STATE / "storage-ssh"
    if not key.exists():
        run(["ssh-keygen", "-q", "-t", "ed25519", "-N", "", "-C", "starlings-ci-storage-controller", "-f", str(key)])
    return key.read_text(), (STATE / "storage-ssh.pub").read_text().strip()


def subnet_for(itype):
    """A default subnet in an availability zone that offers the instance type."""
    zones = aws("ec2", "describe-instance-type-offerings", "--location-type", "availability-zone",
                "--filters", f"Name=instance-type,Values={itype}", query="InstanceTypeOfferings[].Location") or []
    subnets = aws("ec2", "describe-subnets", "--filters", "Name=default-for-az,Values=true",
                  query="Subnets[].[AvailabilityZone,SubnetId]") or []
    for zone, subnet in sorted(subnets):
        if zone in zones:
            return subnet
    raise Fail(f"no default subnet in a zone that offers {itype}")


def launch(role, user_data, sgs, spec):
    ami = aws("ssm", "get-parameter", "--name", spec.get("ami") or (DLAMI if spec.get("gpu") else UBUNTU),
              query="Parameter.Value")
    disks = [{"DeviceName": "/dev/sda1", "Ebs": {"VolumeSize": spec["disk"], "VolumeType": "gp3",
                                                  "DeleteOnTermination": True}}]
    if spec.get("data_disk"):
        disks.append({"DeviceName": "/dev/sdf", "Ebs": {"VolumeSize": spec["data_disk"], "VolumeType": "gp3",
                                                         "DeleteOnTermination": True}})
    key = Path.home() / ".ssh" / "glyd-lambda.pub"
    if key.exists():  # operator SSH for debugging; the security group itself admits no inbound SSH
        user_data = user_data.replace("set -euxo pipefail\n", "set -euxo pipefail\nmkdir -p /home/ubuntu/.ssh && "
                                      f"echo {shlex.quote(key.read_text().strip())} >> /home/ubuntu/.ssh/authorized_keys\n", 1)
    STATE.mkdir(mode=0o700, exist_ok=True)
    ud = STATE / f"user-data-{role}"
    ud.write_text(user_data + IDLE_GUARD)
    ud.chmod(0o600)
    try:
        iid = aws("ec2", "run-instances", "--image-id", ami, "--instance-type", spec["type"],
                  "--security-group-ids", *sgs, "--subnet-id", subnet_for(spec["type"]), "--user-data", f"file://{ud}",
                  "--block-device-mappings", json.dumps(disks),
                  "--metadata-options", "HttpTokens=required,HttpEndpoint=enabled",
                  *(["--iam-instance-profile", f"Name={spec['profile']}"] if spec.get("profile") else []),
                  "--tag-specifications", json.dumps([{"ResourceType": t, "Tags": tags(role)}
                                                      for t in ("instance", "volume")]),
                  query="Instances[0].InstanceId")
    finally:
        ud.unlink(missing_ok=True)  # it holds a runner token or provider secrets
    aws("ec2", "wait", "instance-running", "--instance-ids", iid)
    return iid


def cmd_up(a):
    role, spec = a.name, HOSTS[a.name]
    if instances(role):
        raise Fail(f"{role} already exists; use start/stop/down")
    sgs = [security_group()]
    if role == "providers":
        sgs += [web_group(), ssh_group()]
        alloc = aws("ec2", "allocate-address", "--domain", "vpc", "--tag-specifications",
                    json.dumps([{"ResourceType": "elastic-ip", "Tags": tags(role)}]))
        host = alloc["PublicIp"].replace(".", "-") + ".sslip.io"
        s = provider_secrets()
        iid = launch(role, providers_setup(host, s["token"], s["vllm_key"]), sgs, spec)
        aws("ec2", "associate-address", "--instance-id", iid, "--allocation-id", alloc["AllocationId"])
        base = f"https://{host}/{s['token']}"
        for name, value in (("OLLAMA_BASE_URL", f"{base}/ollama"), ("VLLM_BASE_URL", f"{base}/vllm/v1"),
                            ("VLLM_API_KEY", s["vllm_key"])):
            run(["gh", "secret", "set", name, "-R", REPO, "--env", "provider-qualification", "--body", value])
        for name, value in (("OLLAMA_QUALIFICATION_MODEL", OLLAMA_MODEL), ("VLLM_QUALIFICATION_MODEL", VLLM_MODEL)):
            run(["gh", "variable", "set", name, "-R", REPO, "--env", "provider-qualification", "--body", value])
        print(f"providers: {spec['type']} {iid} at https://{host}/ (paths are secret); "
              "OLLAMA_BASE_URL, VLLM_BASE_URL, VLLM_API_KEY set on provider-qualification")
        return
    if role == "storage-victim":
        ensure_profile(spec["profile"], "victim-policy.json")
        _, pub = storage_key()
        ud = (STORAGE / "victim-cloud-init.sh").read_text().replace("@CONTROLLER_SSH_PUBKEY@", pub)
        iid = launch(role, ud, [security_group(), victim_group()], spec)
        vol = aws("ec2", "describe-volumes", "--filters", f"Name=attachment.instance-id,Values={iid}",
                  "Name=attachment.device,Values=/dev/sdf", query="Volumes[0].VolumeId")
        aws("ec2", "create-tags", "--resources", vol, "--tags", json.dumps([{"Key": "StarlingsStorage", "Value": "data"}]))
        print(f"storage-victim: {spec['type']} {iid}, data volume {vol} tagged StarlingsStorage=data")
        return
    if role == "build":
        iid = launch(role, build_setup(), sgs + [ssh_group()], spec)
        ip = aws("ec2", "describe-instances", "--instance-ids", iid,
                 query="Reservations[0].Instances[0].PublicIpAddress")
        print(f"build: {spec['type']} {iid} ubuntu@{ip} (ready when /var/lib/starlings-ci-ready exists)")
        return
    token = gh("api", "-X", "POST", f"repos/{REPO}/actions/runners/registration-token", "--jq", ".token")
    version = gh("api", "repos/actions/runner/releases/latest", "--jq", ".tag_name").lstrip("v")
    extra = model_setup() if role == "model" else ""
    if role == "destructive-storage":
        ensure_profile(spec["profile"], "controller-policy.json")
        victim = instances("storage-victim", states=("running",))
        if not victim:
            raise Fail("launch the victim first: ci_hosts.py up storage-victim")
        v = victim[0]
        vol = aws("ec2", "describe-volumes", "--filters", f"Name=attachment.instance-id,Values={v['InstanceId']}",
                  "Name=tag:StarlingsStorage,Values=data", query="Volumes[0].VolumeId")
        priv, _ = storage_key()
        extra = (STORAGE / "controller-extra.sh").read_text() + f"""
install -d -m 700 -o runner -g runner /home/runner/.ssh
cat > /home/runner/.ssh/storage-victim <<'KEY'
{priv.strip()}
KEY
chown runner:runner /home/runner/.ssh/storage-victim && chmod 600 /home/runner/.ssh/storage-victim
cat > /home/runner/storage-victim.env <<'ENV'
STARLINGS_STORAGE_VICTIM_INSTANCE_ID={v['InstanceId']}
STARLINGS_STORAGE_VICTIM_ADDRESS={v['PrivateIpAddress']}
STARLINGS_STORAGE_DATA_VOLUME_ID={vol}
STARLINGS_STORAGE_SSH_KEY=/home/runner/.ssh/storage-victim
ENV
chown runner:runner /home/runner/storage-victim.env
"""
    iid = launch(role, runner_setup(role, spec["label"], token, version, extra), sgs, spec)
    print(f"{role}: {spec['type']} {iid}; runner starlings-{role}-1 ({spec['label']}) registers when setup ends")


def one(role):
    found = instances(role)
    if not found:
        raise Fail(f"no {role} host")
    return found[0]["InstanceId"]


def cmd_start(a):
    aws("ec2", "start-instances", "--instance-ids", one(a.name))
    print(f"{a.name}: starting")


def cmd_guard(a):
    """Install the idle stop on a running host that admits operator SSH (build, providers)."""
    ip = aws("ec2", "describe-instances", "--instance-ids", one(a.name),
             query="Reservations[0].Instances[0].PublicIpAddress")
    key = Path.home() / ".ssh" / "glyd-lambda"
    run(["ssh", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=accept-new", "-i", str(key), f"ubuntu@{ip}",
         "sudo bash -s"], input=IDLE_GUARD)
    print(f"{a.name}: stops itself after {IDLE_MINUTES} idle minutes")


def cmd_stop(a):
    aws("ec2", "stop-instances", "--instance-ids", one(a.name))
    print(f"{a.name}: stopping (stays registered; EBS is still billed)")


def cmd_down(a):
    iid = one(a.name)
    if HOSTS[a.name].get("label"):
        name = f"starlings-{a.name}-1"
        rid = gh("api", f"repos/{REPO}/actions/runners", "--jq", f'.runners[] | select(.name=="{name}") | .id')
        if rid:
            gh("api", "-X", "DELETE", f"repos/{REPO}/actions/runners/{rid}")
    aws("ec2", "terminate-instances", "--instance-ids", iid)
    for addr in aws("ec2", "describe-addresses", "--filters", f"Name=tag:Project,Values={PROJECT}",
                    f"Name=tag:Role,Values={a.name}", query="Addresses") or []:
        if addr.get("AssociationId"):
            aws("ec2", "disassociate-address", "--association-id", addr["AssociationId"])
        aws("ec2", "release-address", "--allocation-id", addr["AllocationId"])
    print(f"{a.name}: terminated {iid}")


def cmd_status(_):
    runners = json.loads(gh("api", f"repos/{REPO}/actions/runners") or "{}").get("runners", [])
    online = {r["name"]: r["status"] for r in runners}
    for i in instances():
        role = next(t["Value"] for t in i.get("Tags", []) if t["Key"] == "Role")
        print(f"{role:20s} {i['InstanceType']:12s} {i['State']['Name']:9s} {i['InstanceId']} "
              f"${PRICE.get(i['InstanceType'], 0):.3f}/h runner={online.get(f'starlings-{role}-1', '-')}")


def main(argv=None):
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    sub = p.add_subparsers(dest="cmd", required=True)
    for c in ("up", "start", "stop", "down", "guard"):
        sub.add_parser(c).add_argument("name", choices=sorted(HOSTS))
    sub.add_parser("status")
    a = p.parse_args(argv)
    try:
        {"up": cmd_up, "start": cmd_start, "stop": cmd_stop, "down": cmd_down, "guard": cmd_guard, "status": cmd_status}[a.cmd](a)
    except Fail as e:
        print(f"error: {e}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
