#!/usr/bin/env python3
"""Run the destructive storage profile exercise on an AWS victim and write storage-observation.json.

Runs on the controller (the `starlings-destructive-storage` runner host), never on the victim.
The controller survives every fault, reaches the victim over SSH, and calls the EC2 API with an
instance role limited to the victim. For each scenario, in SCENARIO_CONTRACT order, it starts a
fresh installation on the victim's dedicated EBS data volume, runs an acknowledged write workload,
publishes a signed backup to the S3 Object Lock bucket, injects the real fault, recovers, and
measures every timestamp on the controller's clock:

* host-power-loss: `ec2 stop-instances --skip-os-shutdown --force`, then start; local journal;
* torn-write: the dm table under the mounted filesystem is switched to dm-flakey `drop_writes`;
* device-loss: `ec2 detach-volume --force` of the data volume while Starlings writes.

Raw evidence stays in --evidence-dir; see docs/STORAGE_PROFILE_QUALIFICATION.md.
"""

from __future__ import annotations

import argparse
import base64
import datetime as dt
import hashlib
import json
import math
import os
import re
import shlex
import subprocess
import sys
import threading
import time
from pathlib import Path
from typing import Any, Callable, Sequence

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS))
import storage_profile_qualification as spq  # noqa: E402

HARNESS_ID = "starlings-storage-fault-harness-v1"
ADDR = "127.0.0.1:7777"
CTL = "/usr/local/bin/starlingsctl"
CONFIG = "/etc/starlings/config.toml"
KEYS = "/etc/starlings/keys"
STORAGE_KEY = f"{KEYS}/storage.json"
TRUST = f"{KEYS}/backup-trust.json"
MOUNT = "/srv/starlings"
BACKUPS = f"{MOUNT}/backups"
RECOVERY = "/var/lib/starlings-recovery"
DM_NAME = "starlings-data"
CLEAN_SHUTDOWN = "/var/lib/starlings-victim/clean-shutdown"
BUSY_BACKUP = "another backup publication or retention pass is active"
CONFIG_TOML = f"""llm_provider = "local"
default_model = "not-qualified"
data_dir = "{MOUNT}/data"
setup_complete = true
permission_profile = "standard"

[api_keys]
local = "http://127.0.0.1:11434"

[backup]
enabled = true
root = "{BACKUPS}"
interval_seconds = 3600
run_on_start = true
keep_latest = 24
max_age_seconds = 604800
signing_key_path = "{KEYS}/backup.pk8"
signing_key_id = "victim-backup-1"

[storage_encryption]
required = true
key_path = "{STORAGE_KEY}"
"""
MECHANISMS = {sid: contract["fault_mechanism"] for sid, contract in spq.SCENARIO_CONTRACT.items()}


class HarnessError(RuntimeError):
    pass


def rfc3339(seconds: float, *, ceil: bool = False) -> str:
    """Whole UTC seconds: the validator recomputes RPO/RTO and rejects fractional durations."""
    value = math.ceil(seconds) if ceil else math.floor(seconds)
    return dt.datetime.fromtimestamp(value, dt.timezone.utc).strftime("%Y-%m-%dT%H:%M:%SZ")


def sha256(text: str | bytes) -> str:
    return hashlib.sha256(text.encode() if isinstance(text, str) else text).hexdigest()


def canonical(value: Any) -> str:
    return json.dumps(value, sort_keys=True, separators=(",", ":"))


def device_path(volume_id: str) -> str:
    return "/dev/disk/by-id/nvme-Amazon_Elastic_Block_Store_" + volume_id.replace("-", "")


def run_process(argv: Sequence[str], input: str | None = None, timeout: float | None = None):
    try:
        done = subprocess.run(list(argv), input=input, capture_output=True, text=True, timeout=timeout)
    except subprocess.TimeoutExpired:
        return 124, "", f"timed out after {timeout}s"
    return done.returncode, done.stdout, done.stderr


class Clock:
    now = staticmethod(time.time)
    sleep = staticmethod(time.sleep)


class Ec2:
    def __init__(self, region: str, runner: Callable = run_process):
        self.region, self.runner = region, runner

    def call(self, *args: str) -> dict[str, Any]:
        code, out, err = self.runner(["aws", "ec2", *args, "--region", self.region, "--output", "json"],
                                     timeout=1800)
        if code:
            raise HarnessError(f"aws ec2 {args[0]} failed: {err.strip()[-300:]}")
        return json.loads(out) if out.strip() else {}

    def refused(self, *args: str) -> str:
        """EC2 answers a permitted --dry-run with the DryRunOperation error; anything else is returned."""
        code, _, err = self.runner(["aws", "ec2", *args, "--dry-run", "--region", self.region,
                                    "--output", "json"], timeout=120)
        return "" if code != 0 and "DryRunOperation" in err else (err.strip()[-200:] or "no DryRunOperation")

    def instance(self, instance_id: str) -> dict[str, Any]:
        return self.call("describe-instances", "--instance-ids", instance_id)["Reservations"][0]["Instances"][0]

    def volume(self, volume_id: str) -> dict[str, Any]:
        return self.call("describe-volumes", "--volume-ids", volume_id)["Volumes"][0]

    def power_cut(self, instance_id: str) -> dict[str, Any]:
        # --force alone first tries a graceful ACPI shutdown; --skip-os-shutdown bypasses the OS.
        return self.call("stop-instances", "--instance-ids", instance_id, "--skip-os-shutdown", "--force")

    def start(self, instance_id: str) -> dict[str, Any]:
        return self.call("start-instances", "--instance-ids", instance_id)

    def detach(self, volume_id: str, instance_id: str) -> dict[str, Any]:
        return self.call("detach-volume", "--volume-id", volume_id, "--instance-id", instance_id, "--force")

    def attach(self, volume_id: str, instance_id: str, device: str) -> dict[str, Any]:
        return self.call("attach-volume", "--volume-id", volume_id, "--instance-id", instance_id,
                         "--device", device)

    def wait(self, waiter: str, *args: str) -> None:
        self.call("wait", waiter, *args)


class Ssh:
    """Runs one root shell script on the victim per call; secrets travel on stdin only."""

    def __init__(self, host: str, user: str, key: Path, known_hosts: Path,
                 runner: Callable = run_process, popen: Callable = subprocess.Popen):
        self.host, self.user, self.key, self.known_hosts = host, user, key, known_hosts
        self.runner, self.popen = runner, popen

    def argv(self, script: str) -> list[str]:
        options = ("BatchMode=yes", "IdentitiesOnly=yes", "StrictHostKeyChecking=accept-new",
                   f"UserKnownHostsFile={self.known_hosts}", "ConnectTimeout=10",
                   "ServerAliveInterval=5", "ServerAliveCountMax=3")
        return ["ssh", "-i", str(self.key), *[x for o in options for x in ("-o", o)],
                f"{self.user}@{self.host}", "sudo bash -euo pipefail -c " + shlex.quote(script)]

    def run(self, op: str, script: str, input: str | None = None, timeout: float = 1800,
            check: bool = True) -> tuple[int, str, str]:
        code, out, err = self.runner(self.argv(script), input=input, timeout=timeout)
        if check and code:
            raise HarnessError(f"victim {op} failed ({code}): {err.strip()[-300:]}")
        return code, out, err

    def stream(self, op: str, script: str, input: str):
        process = self.popen(self.argv(script), stdin=subprocess.PIPE, stdout=subprocess.PIPE,
                             stderr=subprocess.DEVNULL, text=True)
        process.stdin.write(input)
        process.stdin.close()
        return process


def ctl_script(args: Sequence[str], token: bool = True, s3: bool = False) -> str:
    """starlingsctl as the owner of the data and keys; the last line carries the arguments."""
    head = 'eval "$(/usr/local/sbin/starlings-s3-env)"\n' if s3 else ""
    keep = " --preserve-env=AWS_ACCESS_KEY_ID,AWS_SECRET_ACCESS_KEY,AWS_SESSION_TOKEN" if s3 else ""
    body = ("IFS= read -r STARLINGS_SERVER_TOKEN; export STARLINGS_SERVER_TOKEN; " if token else "") + 'exec "$@"'
    addr = ["--addr", ADDR] if token else []
    return f"{head}exec sudo -u starlings{keep} bash -c {shlex.quote(body)} ctl " + shlex.join([CTL, *addr, *args])


WRITER = r"""IFS= read -r STARLINGS_SERVER_TOKEN; export STARLINGS_SERVER_TOKEN
echo $$ > {recovery}/writer.pid
i=0
while :; do
  i=$((i+1))
  if timeout 20 {ctl} --addr {addr} create "w-$0-$i" storage-fault-write stub read-only 3 > /dev/null 2>&1
  then echo "ack $i"; else echo "fail $i"; fi
  sleep "$1"
done"""


class Writer:
    """Acknowledged writes, stamped on the controller's clock when the ack line arrives."""

    def __init__(self, process, clock: Clock):
        self.process, self.clock = process, clock
        self.acks: list[tuple[int, float]] = []
        self.failures = 0
        self.lock = threading.Lock()
        self.thread = threading.Thread(target=self._read, daemon=True)
        self.thread.start()

    def _read(self) -> None:
        for line in self.process.stdout:
            status, _, seq = line.strip().partition(" ")
            with self.lock:
                if status == "ack" and seq.isdigit():
                    self.acks.append((int(seq), self.clock.now()))
                elif status == "fail":
                    self.failures += 1

    def acked(self) -> list[tuple[int, float]]:
        with self.lock:
            return list(self.acks)

    def stop(self) -> None:
        if self.process.poll() is None:
            self.process.terminate()
        try:
            self.process.wait(timeout=10)
        except subprocess.TimeoutExpired:
            self.process.kill()
        self.thread.join(timeout=10)


class Victim:
    def __init__(self, ssh: Ssh, clock: Clock, volume_id: str):
        self.ssh, self.clock, self.volume_id = ssh, clock, volume_id
        self.device = device_path(volume_id)

    def sh(self, op: str, script: str, **kwargs) -> str:
        return self.ssh.run(op, script, **kwargs)[1]

    def ctl(self, token: str, *args: str, check: bool = True) -> tuple[int, str]:
        code, out, err = self.ssh.run("ctl", ctl_script(args), input=token + "\n", timeout=600, check=check)
        return code, out if code == 0 else err

    def ctl_json(self, token: str, *args: str) -> dict[str, Any]:
        return json.loads(self.ctl(token, *args)[1])

    def offline(self, *args: str) -> dict[str, Any]:
        return json.loads(self.sh("ctl", ctl_script(args, token=False)))

    def s3(self, *args: str) -> str:
        return self.sh("ctl", ctl_script(args, token=False, s3=True))

    def boot_id(self, timeout: float = 30) -> str:
        return self.sh("boot-id", "cat /proc/sys/kernel/random/boot_id", timeout=timeout).strip()

    def facts(self) -> dict[str, str]:
        out = self.sh("facts", f"""uname -s; uname -m; uname -r
test -f /var/lib/starlings-victim/ready || {{ echo "cloud-init has not finished" >&2; exit 3; }}
modprobe dm_flakey && dmsetup targets | grep -q '^flakey' || {{ echo "dm-flakey is unavailable" >&2; exit 3; }}""")
        system, machine, kernel = out.split()[:3]
        return {"os": system.lower(), "arch": machine, "kernel": kernel}

    def install(self, commit: str, archive: bytes) -> dict[str, str]:
        """Build the exact commit on the victim; the release profile host differs from the controller."""
        src = f"/opt/starlings-src/{commit}"
        code, out, _ = self.ssh.run("installed", "cat /opt/starlings-src/installed", check=False)
        if code or out.strip() != commit:
            self.sh("install", f"""rm -rf {src} && install -d -o ubuntu -g ubuntu {src}
base64 -d | tar -xz -C {src}
chown -R ubuntu:ubuntu {src}
sudo -u ubuntu -H bash -lc 'cd {src} && cargo build --release --locked -p starlings-cli --bin starlings-server --bin starlingsctl'
install -m 0755 {src}/target/release/starlings-server {src}/target/release/starlingsctl /usr/local/bin/
echo {commit} > /opt/starlings-src/installed""", input=base64.b64encode(archive).decode(), timeout=7200)
        out = self.sh("binaries", "sha256sum /usr/local/bin/starlings-server /usr/local/bin/starlingsctl")
        return {Path(path).name: digest for digest, path in (line.split() for line in out.splitlines())}

    def configure(self, token: str) -> str:
        self.sh("configure", f"""test -f {STORAGE_KEY} || sudo -u starlings {CTL} storage-key-generate victim-storage-1 {STORAGE_KEY} > /dev/null
test -f {TRUST} || sudo -u starlings {CTL} backup-key-generate victim-backup-1 {KEYS}/backup.pk8 {TRUST} > /dev/null
cat > {CONFIG}.new <<'EOF'
{CONFIG_TOML}EOF
install -m 0600 -o starlings -g starlings {CONFIG}.new {CONFIG} && rm {CONFIG}.new
IFS= read -r token
umask 077
printf 'STARLINGS_SERVER_CONFIG={CONFIG}\\nSTARLINGS_SERVER_TOKEN=%s\\nRUST_LOG=info\\n' "$token" > /etc/starlings/server.env
echo {self.volume_id} > /etc/starlings/data-volume
systemctl daemon-reload
systemctl enable starlings-data.service starlings.service""", input=token + "\n")
        return self.sh("trust", f"cat {TRUST}")

    def reset_data(self) -> dict[str, str]:
        out = self.sh("reset-data", f"""systemctl stop starlings.service || true
starlings-data reset
systemctl start starlings-data.service
dmsetup table {DM_NAME}
echo ---
dumpe2fs -h /dev/mapper/{DM_NAME} 2>/dev/null | grep -E '^(Filesystem features|Block size|Inode size|Journal features|Journal size|Default mount options):'
echo ---
findmnt -no FSTYPE,OPTIONS {MOUNT}""")
        table, fs, mount = (part.strip() for part in out.split("---\n"))
        return {"table": table, "filesystem": fs, "mount": mount}

    def start_server(self) -> None:
        self.sh("start", "systemctl reset-failed starlings.service || true\nsystemctl start starlings.service")

    def kill_server(self) -> None:
        self.sh("kill", "systemctl kill -s KILL starlings.service || true\n"
                        "systemctl stop starlings.service || true\nsystemctl reset-failed starlings.service || true")

    def start_writer(self, scenario: str, token: str, interval: float) -> Writer:
        body = WRITER.format(recovery=RECOVERY, ctl=CTL, addr=ADDR)
        script = f"exec sudo -u starlings bash -c {shlex.quote(body)} {shlex.quote(scenario)} {interval}"
        return Writer(self.ssh.stream("writer", script, token + "\n"), self.clock)

    def stop_writer(self) -> None:
        self.ssh.run("stop-writer", f"test -f {RECOVERY}/writer.pid && kill $(cat {RECOVERY}/writer.pid) || true\n"
                                    f"rm -f {RECOVERY}/writer.pid", timeout=60, check=False)

    def put(self, path: str, content: str) -> None:
        self.sh("put", f"install -D -m 0600 -o starlings -g starlings /dev/stdin {shlex.quote(path)}",
                input=content)

    def flakey_on(self) -> str:
        """Swap the live table under the mounted filesystem without freezing or flushing it."""
        return self.sh("flakey-on", f"""size=$(blockdev --getsz {self.device})
dmsetup load {DM_NAME} --table "0 $size flakey $(readlink -f {self.device}) 0 0 3600 1 drop_writes"
dmsetup suspend --nolockfs --noflush {DM_NAME}
dmsetup resume {DM_NAME}
dmsetup table {DM_NAME}""").strip()

    def torn_readback(self, scenario: str) -> str:
        """Discard everything still cached, restore the linear table, and look at what the media kept."""
        quarantine = f"{RECOVERY}/torn-{scenario}-{int(self.clock.now())}"
        return self.sh("torn-readback", f"""systemctl kill -s KILL starlings.service || true
systemctl stop starlings.service || true
systemctl reset-failed starlings.service || true
umount {MOUNT}
echo 3 > /proc/sys/vm/drop_caches
size=$(blockdev --getsz {self.device})
dmsetup load {DM_NAME} --table "0 $size linear $(readlink -f {self.device}) 0"
dmsetup suspend {DM_NAME}
dmsetup resume {DM_NAME}
echo "table: $(dmsetup table {DM_NAME})"
fsck.ext4 -fn /dev/mapper/{DM_NAME} > /dev/null 2>&1 && echo fsck_exit=0 || echo fsck_exit=$?
if starlings-data up; then
  echo mounted=1
  install -d -m 700 -o starlings -g starlings {quarantine}
  cp -a {MOUNT}/data/. {quarantine}/
  cd {quarantine} && sha256sum * || true
else
  echo mounted=0
fi""")

    def device_present(self) -> bool:
        code, _, _ = self.ssh.run("device", f"test -b {self.device}", timeout=60, check=False)
        return code == 0

    def device_loss_cleanup(self) -> str:
        return self.sh("device-cleanup", f"""systemctl kill -s KILL starlings.service || true
systemctl stop starlings.service || true
systemctl reset-failed starlings.service || true
umount -l {MOUNT} || true
dmsetup remove --force {DM_NAME} || true
lsblk -dno NAME,SERIAL
journalctl -k -b 0 -o short-iso --no-pager | grep -iE 'nvme|blk_update_request|I/O error' | tail -n 40 || true""")

    def unclean_records(self, boot_id: str) -> dict[str, Any]:
        previous = boot_id.replace("-", "")
        out = self.sh("unclean-records", f"""test -e {CLEAN_SHUTDOWN}/{boot_id} && echo marker=present || echo marker=absent
echo ---
journalctl -b 0 -o cat --no-pager | grep -i 'uncleanly shut down' | head -n 5 || true
echo ---
journalctl -k -b 0 -o cat --no-pager | grep -E 'EXT4-fs .*recovery complete' | head -n 5 || true
echo ---
journalctl -b {previous} -o cat --no-pager | grep -cE 'Reached target .*(Power-Off|System Shutdown)|systemd-shutdown' || true""")
        marker, journald, ext4, shutdown = (part.strip() for part in out.split("---\n"))
        return {"clean_shutdown_marker": marker.removeprefix("marker="), "journald_unclean": journald,
                "ext4_journal_recovery": ext4, "previous_boot_shutdown_entries": int(shutdown or 0)}


class Exercise:
    def __init__(self, args: argparse.Namespace, ec2: Ec2, victim: Victim, clock: Clock,
                 source: dict[str, Any], log: Callable[[str], None] = print):
        self.a, self.ec2, self.v, self.clock, self.source, self.log = args, ec2, victim, clock, source, log
        self.system_token = os.urandom(24).hex()
        self.custody = args.evidence_dir / "custody"
        self.fs_config: str | None = None

    # ---- setup (before the exercise clock starts) ----

    def setup(self, archive: bytes) -> dict[str, Any]:
        a = self.a
        instance = self.ec2.instance(a.victim_instance_id)
        volume = self.ec2.volume(a.data_volume_id)
        tags = {t["Key"]: t["Value"] for t in volume.get("Tags", [])}
        attached = [x for x in volume.get("Attachments", []) if x.get("InstanceId") == a.victim_instance_id]
        if instance["State"]["Name"] != "running":
            raise HarnessError("victim instance must be running")
        if tags.get("StarlingsStorage") != "data" or not attached or attached[0]["Device"] != a.data_device:
            raise HarnessError("data volume must be tagged StarlingsStorage=data and attached at --data-device")
        if any(b.get("Ebs", {}).get("VolumeId") == a.data_volume_id and b["DeviceName"] == instance.get("RootDeviceName")
               for b in instance.get("BlockDeviceMappings", [])):
            raise HarnessError("refusing to fault the victim's root volume")
        checks = {
            "stop-instances": ("stop-instances", "--instance-ids", a.victim_instance_id, "--skip-os-shutdown", "--force"),
            "start-instances": ("start-instances", "--instance-ids", a.victim_instance_id),
            "detach-volume": ("detach-volume", "--volume-id", a.data_volume_id, "--instance-id",
                              a.victim_instance_id, "--force"),
        }
        denied = {name: reason for name, call in checks.items() if (reason := self.ec2.refused(*call))}
        if denied:
            raise HarnessError(f"controller role is refused: {denied}")
        facts = self.v.facts()
        if (facts["os"], facts["arch"]) != ("linux", "x86_64"):
            raise HarnessError("victim must be Linux x86_64")
        local_boot = Path("/proc/sys/kernel/random/boot_id")
        if local_boot.exists() and local_boot.read_text().strip() == self.v.boot_id():
            raise HarnessError("the controller must not be the victim: it has to survive the power cut")
        binaries = self.v.install(self.source["commit"], archive)
        trust = self.v.configure(self.system_token)
        self.write_custody("backup-trust.json", trust)
        return {"instance_type": instance["InstanceType"], "image_id": instance["ImageId"],
                "kernel": facts["kernel"], "volume_type": volume["VolumeType"], "volume_size_gib": volume["Size"],
                "volume_iops": volume.get("Iops"), "volume_throughput": volume.get("Throughput"),
                "data_device": a.data_device, "binaries_sha256": binaries, "config_toml": CONFIG_TOML}

    def write_custody(self, name: str, content: str) -> Path:
        path = self.custody / name
        path.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
        path.write_text(content)
        path.chmod(0o600)
        return path

    # ---- shared steps ----

    def wait_healthy(self, key: str, timeout: float) -> bool:
        deadline = self.clock.now() + timeout
        while True:
            try:
                if self.v.ctl(key, "list", check=False)[0] == 0:
                    return True
            except HarnessError:
                pass
            if self.clock.now() >= deadline:
                return False
            self.clock.sleep(2)

    def wait_until(self, condition: Callable[[], bool], timeout: float, what: str) -> float:
        deadline = self.clock.now() + timeout
        while not condition():
            if self.clock.now() >= deadline:
                raise HarnessError(f"timed out waiting for {what}")
            self.clock.sleep(2)
        return self.clock.now()

    def bootstrap(self) -> dict[str, str]:
        t = self.system_token
        ids: dict[str, str] = {}
        for tenant in ("alpha", "beta"):
            tid = self.v.ctl_json(t, "tenant-create", tenant)["id"]
            uid = self.v.ctl_json(t, "--tenant", tid, "user-create", f"{tenant}-admin",
                                  f"{tenant}-admin@example.test", "admin")["id"]
            ids[f"{tenant}_key"] = self.v.ctl(t, "--tenant", tid, "api-key-issue", uid, f"{tenant}-key")[1].strip()
        ids["probe"] = self.v.ctl_json(ids["alpha_key"], "create", "probe-readonly", "enforcement probe",
                                       "stub", "read-only", "3")["id"]
        ids["sentinel"] = self.v.ctl_json(ids["beta_key"], "create", "beta-sentinel", "tenant boundary",
                                          "stub", "standard", "3")["id"]
        return ids

    def backup_create(self, name: str) -> dict[str, Any]:
        for _ in range(30):
            code, out = self.v.ctl(self.system_token, "backup-create", BACKUPS, name, check=False)
            if code == 0:
                return json.loads(out)
            if BUSY_BACKUP not in out:
                raise HarnessError(f"backup-create failed: {out.strip()[-300:]}")
            self.clock.sleep(2)  # the scheduler's start-up backup holds the publication lock
        raise HarnessError("backup-create stayed blocked by another backup")

    def publish(self, scenario: str) -> dict[str, Any]:
        a = self.a
        name = f"pre-{scenario}"
        manifest = self.backup_create(name)
        backup = f"{BACKUPS}/{name}"
        anchor = f"{RECOVERY}/{a.exercise_id}/{scenario}/anchor.json"
        self.v.sh("anchor-dir", f"install -d -m 700 -o starlings -g starlings {RECOVERY}/{a.exercise_id}/{scenario}")
        self.v.offline("backup-anchor-create", backup, TRUST, anchor, "--storage-key", STORAGE_KEY)
        retain = rfc3339(self.clock.now() + a.retention_days * 86400)
        prefix = f"qualifications/storage-profile/{a.exercise_id}/{scenario}"
        receipt = self.v.s3("backup-remote-publish", backup, TRUST, anchor, a.endpoint, a.bucket, prefix, retain,
                            "--region", a.region, "--storage-key", STORAGE_KEY, "--confirm-compliance-lock")
        published = json.loads(receipt)
        if published["manifest"]["sha256"] != manifest["sha256"]:
            raise HarnessError("published manifest differs from the created backup")
        self.write_custody(f"{scenario}/publication-receipt.json", receipt)
        self.write_custody(f"{scenario}/anchor.json", self.v.sh("read-anchor", f"cat {anchor}"))
        return {"name": name, "prefix": prefix, "retain_until": retain, "manifest": manifest,
                "objects": published["objects"]}

    def stage_custody(self, scenario: str, tag: str) -> dict[str, str]:
        """Recovery uses the controller's copies, never the victim's own anchor or receipt."""
        base = f"{RECOVERY}/{self.a.exercise_id}/{scenario}/{tag}"
        paths = {"receipt": f"{base}/receipt.json", "anchor": f"{base}/anchor.json", "trust": f"{base}/trust.json"}
        sources = {"receipt": f"{scenario}/publication-receipt.json", "anchor": f"{scenario}/anchor.json",
                   "trust": "backup-trust.json"}
        for key, path in paths.items():
            self.v.put(path, (self.custody / sources[key]).read_text())
        return paths

    def fetch(self, scenario: str, publication: dict[str, Any], dest: str, tag: str) -> tuple[dict, dict]:
        a, paths = self.a, self.stage_custody(scenario, tag)
        report = json.loads(self.v.s3("backup-remote-fetch", a.endpoint, a.bucket, publication["prefix"],
                                      paths["receipt"], dest, paths["trust"], paths["anchor"],
                                      "--region", a.region, "--storage-key", STORAGE_KEY))
        return report, paths

    def remote_restore(self, scenario: str, publication: dict[str, Any]) -> dict[str, Any]:
        self.v.kill_server()
        self.v.reset_data()
        dest = f"{MOUNT}/recovered/{publication['name']}"
        fetched, paths = self.fetch(scenario, publication, dest, "restore")
        recovered = self.v.offline("backup-disaster-recover", dest, CONFIG, paths["trust"], paths["anchor"],
                                   "--confirm-offline")
        self.v.start_server()
        sha = publication["manifest"]["sha256"]
        verified = (fetched["manifest"]["sha256"] == sha and recovered["restore"]["manifest"]["sha256"] == sha
                    and recovered["restore"]["manifest"]["installation_id"] == publication["manifest"]["installation_id"])
        return {"fetch": fetched, "disaster_recovery": recovered, "artifact_verified": verified,
                "enforcement_rearmed": recovered.get("enforcement_rearmed") is True}

    def recovered_writes(self, key: str, scenario: str) -> set[int]:
        pattern = re.compile(rf"^w-{re.escape(scenario)}-(\d+)$")
        found = set()
        for line in self.v.ctl(key, "list")[1].splitlines():
            parts = line.split("\t")
            match = pattern.match(parts[-1]) if len(parts) == 3 else None
            if match:
                found.add(int(match.group(1)))
        return found

    def tenant_probe(self, ids: dict[str, str]) -> dict[str, Any]:
        leaked = [line for line in self.v.ctl(ids["beta_key"], "list")[1].splitlines()
                  if ids["probe"] in line or "\tw-" in line or "\tprobe-" in line]
        cross_code, _ = self.v.ctl(ids["beta_key"], "capabilities", ids["probe"], check=False)
        return {"beta_list_foreign_entries": len(leaked), "beta_read_alpha_agent_succeeded": cross_code == 0,
                "unexpected_accesses": len(leaked) + (cross_code == 0)}

    def enforcement_probe(self, ids: dict[str, str]) -> dict[str, Any]:
        before = self.v.ctl_json(self.system_token, "gate-stats")["denied_capability"]
        key, agent = ids["alpha_key"], ids["probe"]
        code, out = self.v.ctl(key, "vfs-open", agent, "/tools/write_file", check=False)
        invoke_denied, detail = False, out.strip()[-200:]
        if code == 0:
            handle = json.loads(out)["id"]
            code, detail = self.v.ctl(key, "vfs-invoke", agent, handle,
                                      json.dumps({"path": "enforcement-probe.txt", "content": "must be denied"}),
                                      check=False)
            invoke_denied = code != 0 and "PermissionDenied" in detail
            self.v.ctl(key, "vfs-close", agent, handle, check=False)
        after = self.v.ctl_json(self.system_token, "gate-stats")["denied_capability"]
        return {"write_denied": invoke_denied, "denied_capability_delta": after - before,
                "detail": detail.strip()[-200:], "rearmed": invoke_denied and after > before}

    # ---- scenarios ----

    def scenario(self, scenario: str) -> tuple[dict[str, Any], dict[str, Any]]:
        a, v, clock = self.a, self.v, self.clock
        self.log(f"{scenario}: preparing a fresh installation on the data volume")
        storage = v.reset_data()
        fs_config = canonical({"filesystem": storage["filesystem"], "mount": storage["mount"]})
        if self.fs_config not in (None, fs_config):
            raise HarnessError("filesystem configuration changed between scenarios")
        self.fs_config = fs_config
        v.start_server()
        if not self.wait_healthy_system(300):
            raise HarnessError(f"{scenario}: fresh server did not become healthy")
        ids = self.bootstrap()
        started = clock.now()
        writer = v.start_writer(scenario, ids["alpha_key"], a.write_interval)
        self.wait_until(lambda: len(writer.acked()) >= a.seed_writes, 600, "seed writes")
        publication = self.publish(scenario)
        clock.sleep(a.post_backup_seconds)
        pre_boot = v.boot_id()
        raw: dict[str, Any] = {"scenario_id": scenario, "fault_mechanism": MECHANISMS[scenario],
                               "storage_stack": storage, "publication": publication,
                               "pre_fault": {"boot_id_sha256": sha256(pre_boot)}}
        self.log(f"{scenario}: injecting {MECHANISMS[scenario]}")
        outcome = getattr(self, scenario.replace("-", "_"))(scenario, writer, publication, pre_boot, ids)
        acks = sorted((t, seq) for seq, t in writer.acked())
        raw["workload"] = {"acknowledged": [[seq, round(t, 3)] for t, seq in acks], "failures": writer.failures,
                           "interval_seconds": a.write_interval}
        fault = outcome["fault_at"]
        before = [(t, seq) for t, seq in acks if t <= fault]
        if not before:
            raise HarnessError(f"{scenario}: no write was acknowledged before the fault")
        if not self.wait_healthy(ids["alpha_key"], a.recovery_timeout):
            raise HarnessError(f"{scenario}: recovered server did not become healthy")
        recovered = self.recovered_writes(ids["alpha_key"], scenario)
        tenant = self.tenant_probe(ids)
        enforcement = self.enforcement_probe(ids)
        healthy = clock.now()
        newest = started
        for t, seq in before:  # the recovered prefix: a hole ends it, so RPO never hides a lost write
            if seq not in recovered:
                break
            newest = t
        post_boot = v.boot_id()
        verify = self.backup_create(f"verify-{scenario}-{int(healthy)}")
        try:
            verified = self.v.offline("backup-verify", f"{BACKUPS}/verify-{scenario}-{int(healthy)}",
                                      "--storage-key", STORAGE_KEY, "--require-signature", TRUST)
            quick_check = "ok" if verified["sha256"] == verify["sha256"] else "failed"
        except HarnessError as error:
            quick_check, verified = "failed", {"error": str(error)[-300:]}
        if outcome["source"] == "local-journal":  # also prove the immutable copy of this recovery point
            remote = self.verify_remote_copy(scenario, publication)
            raw["immutable_remote_backup_verified"] = remote
            outcome["artifact_verified"] = remote["verified"]
        installation = publication["manifest"]["installation_id"]
        raw.update({
            "recovery": outcome,
            "recovered_sequences": sorted(recovered),
            "acknowledged_before_fault_missing": [seq for _, seq in before if seq not in recovered],
            "tenant_probe": tenant, "enforcement_probe": enforcement,
            "post_recovery_verification_backup": verified,
            "post_recovery_boot_id_sha256": sha256(post_boot),
            "measured": {"started": started, "last_ack": before[-1][0], "fault": fault,
                         "recovery_started": outcome["recovery_at"], "newest_recovered": newest,
                         "healthy": healthy},
        })
        raw_bytes = (json.dumps(raw, indent=2, sort_keys=True, default=str) + "\n").encode()
        raw_path = a.evidence_dir / "raw" / f"{scenario}.json"
        raw_path.parent.mkdir(mode=0o700, exist_ok=True)
        raw_path.write_bytes(raw_bytes)
        raw_path.chmod(0o600)
        entry = {
            "scenario_id": scenario,
            "started_at": rfc3339(started),
            "last_acknowledged_write_at": rfc3339(before[-1][0]),
            "fault_injected_at": rfc3339(fault),
            "recovery_started_at": rfc3339(outcome["recovery_at"]),
            "newest_recovered_write_at": rfc3339(newest),
            "service_healthy_at": rfc3339(healthy, ceil=True),
            "fault_mechanism": MECHANISMS[scenario],
            "recovery_source": outcome["source"],
            "pre_fault_boot_id_sha256": sha256(pre_boot),
            "post_recovery_boot_id_sha256": sha256(post_boot),
            "expected_fault_observed": outcome["observed"],
            "sqlite_quick_check": quick_check,
            "installation_identity_verified": verify["installation_id"] == installation,
            "recovery_artifact_verified": outcome["artifact_verified"] and quick_check == "ok",
            "enforcement_rearmed": enforcement["rearmed"] and outcome["enforcement_rearmed"],
            "unexpected_tenant_accesses": tenant["unexpected_accesses"],
            "evidence_sha256": sha256(raw_bytes),
        }
        self.log(f"{scenario}: recovered from {outcome['source']}, fault observed={outcome['observed']}")
        return entry, raw

    def wait_healthy_system(self, timeout: float) -> bool:
        return self.wait_healthy(self.system_token, timeout)

    def host_power_loss(self, scenario, writer, publication, pre_boot, ids) -> dict[str, Any]:
        a, ec2 = self.a, self.ec2
        fault = self.clock.now()
        cut = ec2.power_cut(a.victim_instance_id)
        ec2.wait("instance-stopped", "--instance-ids", a.victim_instance_id)
        writer.stop()
        stopped = ec2.instance(a.victim_instance_id)
        recovery = self.clock.now()
        ec2.start(a.victim_instance_id)
        ec2.wait("instance-running", "--instance-ids", a.victim_instance_id)
        self.wait_until(self._reachable, a.recovery_timeout, "the victim to boot")
        post_boot = self.v.boot_id()
        records = self.v.unclean_records(pre_boot)
        observed = (post_boot != pre_boot and records["clean_shutdown_marker"] == "absent"
                    and records["previous_boot_shutdown_entries"] == 0
                    and bool(records["journald_unclean"] or records["ext4_journal_recovery"]))
        outcome: dict[str, Any] = {
            "fault_at": fault, "recovery_at": recovery, "observed": observed, "source": "local-journal",
            "ec2_stop": cut, "ec2_after_stop": {"state": stopped["State"], "reason": stopped.get("StateReason"),
                                                "transition": stopped.get("StateTransitionReason")},
            "unclean_shutdown_records": records, "boot_id_changed": post_boot != pre_boot,
            "artifact_verified": False, "enforcement_rearmed": True,
        }
        if not self.wait_healthy(ids["alpha_key"], a.recovery_timeout):
            self.log(f"{scenario}: local journal did not recover a healthy server; using the remote backup")
            outcome.update(self.remote_restore(scenario, publication), source="immutable-remote-backup")
        return outcome

    def verify_remote_copy(self, scenario: str, publication: dict[str, Any]) -> dict[str, Any]:
        dest = f"{MOUNT}/recovered/verify-{publication['name']}"
        fetched, paths = self.fetch(scenario, publication, dest, "verify")
        manifest = self.v.offline("backup-verify", dest, "--storage-key", STORAGE_KEY, "--require-signature",
                                  paths["trust"], "--require-anchor", paths["anchor"])
        return {"fetch": fetched, "manifest": manifest,
                "verified": manifest["sha256"] == publication["manifest"]["sha256"]}

    def _reachable(self) -> bool:
        try:
            self.v.boot_id(timeout=20)
            return True
        except HarnessError:
            return False

    def torn_write(self, scenario, writer, publication, pre_boot, ids) -> dict[str, Any]:
        a, v = self.a, self.v
        fault = self.clock.now()
        table = v.flakey_on()
        self.clock.sleep(a.torn_window_seconds)
        writer.stop()
        v.stop_writer()
        readback = v.torn_readback(scenario)
        readable = "mounted=1" in readback
        if readable:  # does the kernel accept what the media kept, and which acknowledged writes survived?
            v.start_server()
            readable = self.wait_healthy(ids["alpha_key"], 120)
        survivors = self.recovered_writes(ids["alpha_key"], scenario) if readable else set()
        torn = [seq for seq, t in writer.acked() if t > fault]
        lost = [seq for seq in torn if seq not in survivors]
        observed = "flakey" in table and "drop_writes" in table and (bool(lost) or not readable)
        recovery = self.clock.now()
        restored = self.remote_restore(scenario, publication)
        return {"fault_at": fault, "recovery_at": recovery, "observed": observed,
                "source": "immutable-remote-backup", "fault_table": table, "readback": readback,
                "torn_database_readable": readable, "acknowledged_during_fault": torn,
                "acknowledged_during_fault_lost": lost, **restored}

    def device_loss(self, scenario, writer, publication, pre_boot, ids) -> dict[str, Any]:
        a, ec2, v = self.a, self.ec2, self.v
        if not v.device_present():
            raise HarnessError("the data device is not present before detachment")
        fault = self.clock.now()
        detached = ec2.detach(a.data_volume_id, a.victim_instance_id)
        gone = self.wait_until(lambda: not v.device_present(), 300, "the OS to lose the NVMe device")
        ec2.wait("volume-available", "--volume-ids", a.data_volume_id)
        writer.stop()
        v.stop_writer()
        cleanup = v.device_loss_cleanup()
        state = ec2.volume(a.data_volume_id)["State"]
        observed = state == "available"  # wait_until has already seen the OS lose the device node
        recovery = self.clock.now()
        ec2.attach(a.data_volume_id, a.victim_instance_id, a.data_device)
        ec2.wait("volume-in-use", "--volume-ids", a.data_volume_id)
        self.wait_until(v.device_present, 300, "the replacement device")
        restored = self.remote_restore(scenario, publication)
        return {"fault_at": fault, "recovery_at": recovery, "observed": observed,
                "source": "immutable-remote-backup", "ec2_detach": detached, "device_absent_at": gone,
                "volume_state_after_detach": state, "os_after_detach": cleanup, **restored}

    # ---- whole exercise ----

    def run(self, setup: dict[str, Any]) -> dict[str, Any]:
        a = self.a
        start = self.clock.now()
        entries = []
        for scenario in spq.SCENARIO_IDS:
            entry, _ = self.scenario(scenario)
            entries.append(entry)
        end = self.clock.now()
        configuration = {"setup": setup, "endpoint": a.endpoint, "bucket": a.bucket, "region": a.region,
                         "retention_days": a.retention_days, "write_interval": a.write_interval,
                         "seed_writes": a.seed_writes, "post_backup_seconds": a.post_backup_seconds,
                         "torn_window_seconds": a.torn_window_seconds, "dm_stack": "linear/flakey over EBS NVMe"}
        observation = {
            "schema_version": spq.SCHEMA_VERSION,
            "qualification_class": spq.OBSERVATION_CLASS,
            "release_candidate": a.release_candidate,
            "source": self.source,
            "environment": {
                "environment_id": a.environment_id,
                "deployment_mode": "single-node",
                "os": "linux",
                "arch": "x86_64",
                "filesystem_type": "ext4",
                "filesystem_configuration_sha256": sha256(self.fs_config or ""),
                "storage_stack_id": f"aws-ebs-{setup['volume_type']}-nvme-dm-linear-ext4",
                "object_store_service_id": a.object_store_service_id or f"aws-s3-{a.region}-object-lock",
                "configuration_sha256": sha256(canonical(configuration)),
            },
            "profile": {"profile_id": spq.SUPPORTED_PROFILE_ID, "target_rpo_seconds": spq.TARGET_RPO_SECONDS,
                        "target_rto_seconds": spq.TARGET_RTO_SECONDS},
            "exercise": {"exercise_id": a.exercise_id, "started_at": rfc3339(start),
                         "ended_at": rfc3339(end, ceil=True), "operator_id": a.operator_id,
                         "harness_id": a.harness_id},
            "scenarios": entries,
        }
        self_check(observation)
        return observation


def self_check(observation: dict[str, Any]) -> None:
    """Fail before writing anything the validator would reject on shape or timeline."""
    exercise = observation["exercise"]
    start, end = spq._timestamp(exercise["started_at"], "start"), spq._timestamp(exercise["ended_at"], "end")
    ids = [spq._validate_scenario(s, exercise_start=start, exercise_end=end)["scenario_id"]
           for s in observation["scenarios"]]
    if ids != list(spq.SCENARIO_IDS):
        raise HarnessError("scenarios are not in SCENARIO_CONTRACT order")
    environment = observation["environment"]
    for field in ("environment_id", "storage_stack_id", "object_store_service_id"):
        spq._identifier(environment[field], field, target=True)
    spq._identifier(exercise["harness_id"], "harness_id", target=True)
    spq._identifier(exercise["exercise_id"], "exercise_id")
    spq._identifier(exercise["operator_id"], "operator_id")


def write_new(path: Path, content: bytes) -> None:
    descriptor = os.open(path, os.O_WRONLY | os.O_CREAT | os.O_EXCL, 0o600)
    with os.fdopen(descriptor, "wb") as target:
        target.write(content)
        target.flush()
        os.fsync(target.fileno())


def git(*args: str) -> str:
    return subprocess.run(["git", *args], cwd=SCRIPTS.parent, check=True, capture_output=True,
                          text=True).stdout.strip()


def exact_source(release_candidate: str) -> dict[str, Any]:
    try:
        commit, dirty = git("rev-parse", "HEAD"), git("status", "--porcelain")
        tagged = git("rev-parse", f"refs/tags/{release_candidate}^{{commit}}")
    except (OSError, subprocess.CalledProcessError) as error:
        raise HarnessError("source identity or release-candidate tag is unavailable") from error
    if dirty:
        raise HarnessError("the checkout must be clean")
    if tagged != commit:
        raise HarnessError("the release-candidate tag must point at the checked-out commit")
    return {"commit": commit, "dirty": False}


def parser() -> argparse.ArgumentParser:
    p = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    p.add_argument("--victim-instance-id", required=True)
    p.add_argument("--data-volume-id", required=True)
    p.add_argument("--data-device", default="/dev/sdf")
    p.add_argument("--ssh-key", type=Path, required=True)
    p.add_argument("--ssh-user", default="ubuntu")
    p.add_argument("--region", default="us-east-1")
    p.add_argument("--endpoint", help="default https://s3.REGION.amazonaws.com")
    p.add_argument("--bucket", required=True)
    p.add_argument("--retention-days", type=int, default=2)
    p.add_argument("--release-candidate", required=True)
    p.add_argument("--environment-id", required=True)
    p.add_argument("--object-store-service-id")
    p.add_argument("--operator-id", required=True)
    p.add_argument("--harness-id", default=HARNESS_ID)
    p.add_argument("--exercise-id", help="default storage-UTCSTAMP")
    p.add_argument("--evidence-dir", type=Path, required=True)
    p.add_argument("--write-interval", type=float, default=0.5)
    p.add_argument("--seed-writes", type=int, default=20)
    p.add_argument("--post-backup-seconds", type=float, default=30)
    p.add_argument("--torn-window-seconds", type=float, default=10)
    p.add_argument("--recovery-timeout", type=float, default=1200)
    return p


def prepare_evidence_dir(path: Path) -> Path:
    path = path.expanduser()
    if not path.is_absolute():
        raise HarnessError("--evidence-dir must be absolute")
    resolved = path.resolve()
    repo = SCRIPTS.parent.resolve()
    if resolved == repo or repo in resolved.parents:
        raise HarnessError("--evidence-dir must be outside the source checkout")
    if (resolved / "storage-observation.json").exists():
        raise HarnessError("--evidence-dir already holds an observation; use a new directory")
    resolved.mkdir(mode=0o700, parents=True, exist_ok=True)
    return resolved


def main(argv: Sequence[str] | None = None, *, ec2: Ec2 | None = None, ssh: Ssh | None = None,
         clock: Clock | None = None, source: dict[str, Any] | None = None, archive: bytes | None = None) -> int:
    a = parser().parse_args(argv)
    a.endpoint = a.endpoint or f"https://s3.{a.region}.amazonaws.com"
    clock = clock or Clock()
    a.exercise_id = a.exercise_id or "storage-" + dt.datetime.fromtimestamp(
        clock.now(), dt.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    a.evidence_dir = prepare_evidence_dir(a.evidence_dir)
    log_file = (a.evidence_dir / "harness.log").open("a")

    def log(message: str) -> None:
        line = f"{rfc3339(clock.now())} {message}"
        print(line, flush=True)
        log_file.write(line + "\n")
        log_file.flush()

    source = source or exact_source(a.release_candidate)
    if archive is None:
        archive = subprocess.run(["git", "archive", "--format=tar.gz", source["commit"]], cwd=SCRIPTS.parent,
                                 check=True, capture_output=True).stdout
    ec2 = ec2 or Ec2(a.region)
    if ssh is None:
        address = ec2.instance(a.victim_instance_id)["PrivateIpAddress"]
        ssh = Ssh(address, a.ssh_user, a.ssh_key, a.evidence_dir / "known_hosts")
    exercise = Exercise(a, ec2, Victim(ssh, clock, a.data_volume_id), clock, source, log)
    log(f"setup: victim {a.victim_instance_id}, data volume {a.data_volume_id}, commit {source['commit']}")
    setup = exercise.setup(archive)
    observation = exercise.run(setup)
    write_new(a.evidence_dir / "storage-observation.json",
              (json.dumps(observation, indent=2) + "\n").encode())
    log(f"wrote {a.evidence_dir / 'storage-observation.json'}")
    return 0


if __name__ == "__main__":
    try:
        raise SystemExit(main())
    except (HarnessError, spq.QualificationError) as error:
        print(f"storage fault harness failed: {error}", file=sys.stderr)
        raise SystemExit(1)
