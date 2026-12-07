import contextlib
import copy
import hashlib
import io
import json
import queue
import shlex
import sys
import tempfile
import unittest
from datetime import datetime, timedelta, timezone
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parents[1]))

import storage_fault_harness as harness  # noqa: E402
import storage_profile_qualification as spq  # noqa: E402

COMMIT = "c" * 40
RC = "v0.4.0-rc.1"
ENVIRONMENT = "aws-storage-victim-1"
INSTANCE, ROOT_VOLUME, DATA_VOLUME = "i-0victim", "vol-0root", "vol-0data"
SCRIPT = Path(__file__).resolve().parents[1] / "storage_fault_harness.py"


class FakeProcess:
    """The writer's SSH session: each line is handed to the reader thread before time moves on."""

    def __init__(self):
        self.lines, self.alive = queue.Queue(), True
        self.stdout = self._iterate()

    def _iterate(self):
        while True:
            line = self.lines.get()
            if line is None:
                self.lines.task_done()
                return
            yield line
            self.lines.task_done()

    def emit(self, line):
        if self.alive:
            self.lines.put(line + "\n")
            self.lines.join()

    def poll(self):
        return None if self.alive else 0

    def terminate(self):
        if self.alive:
            self.alive = False
            self.lines.put(None)

    kill = terminate

    def wait(self, timeout=None):
        return 0


class World:
    """One victim host, its EBS data volume, and the S3 bucket, all in memory."""

    def __init__(self, graceful_stop=False, lose_on_power_cut=(), deny=(), leak=False):
        self.t = 1_780_000_000.0
        self.graceful_stop, self.lose_on_power_cut, self.deny, self.leak = graceful_stop, set(lose_on_power_cut), set(deny), leak
        self.state, self.boot, self.boots = "running", "boot-1", 1
        self.device, self.mounted, self.table = True, False, None
        self.server, self.enabled, self.db = False, False, None
        self.backups, self.s3, self.fetched, self.files = {}, {}, {}, {}
        self.denied_capability, self.busy_once, self.installations = 0, True, 0
        self.process, self.writer_scenario, self.writes, self.interval, self.next_write = None, None, 0, 0.5, 0.0
        self.aws_calls, self.ssh_ops = [], []
        self.system_token = None

    # ---- time and the write workload ----

    def now(self):
        return self.t

    def advance(self, seconds):
        end = self.t + seconds
        while self.process and self.process.alive and self.next_write <= end:
            self.t = self.next_write
            self.write_once()
            self.next_write += self.interval
        self.t = end

    def write_once(self):
        self.writes += 1
        name = f"w-{self.writer_scenario}-{self.writes}"
        if self.state == "running" and self.server and self.mounted and self.device:
            if self.table == "linear":
                self.db["agents"][name] = (f"id-{name}", "alpha")
            self.process.emit(f"ack {self.writes}")
        else:
            self.process.emit(f"fail {self.writes}")

    # ---- AWS CLI ----

    def aws(self, argv, input=None, timeout=None):
        command = argv[2]
        self.aws_calls.append(argv)
        if "--dry-run" in argv:
            if command in self.deny:
                return 254, "", "An error occurred (UnauthorizedOperation)"
            return 254, "", "An error occurred (DryRunOperation): Request would have succeeded"
        self.advance(0.5)
        if command == "describe-instances":
            mappings = [{"DeviceName": "/dev/sda1", "Ebs": {"VolumeId": ROOT_VOLUME}}]
            if self.device:
                mappings.append({"DeviceName": "/dev/sdf", "Ebs": {"VolumeId": DATA_VOLUME}})
            instance = {"InstanceId": INSTANCE, "State": {"Name": self.state}, "InstanceType": "c7i.xlarge",
                        "ImageId": "ami-0jammy", "PrivateIpAddress": "172.31.0.9", "RootDeviceName": "/dev/sda1",
                        "BlockDeviceMappings": mappings, "StateReason": {"Code": "Client.UserInitiatedShutdown"}}
            return 0, json.dumps({"Reservations": [{"Instances": [instance]}]}), ""
        if command == "describe-volumes":
            volume = argv[argv.index("--volume-ids") + 1]
            attachments = [{"InstanceId": INSTANCE, "Device": "/dev/sdf"}] if self.device else []
            tags = [{"Key": "StarlingsStorage", "Value": "data"}] if volume == DATA_VOLUME else []
            body = {"VolumeId": volume, "VolumeType": "gp3", "Size": 20, "Tags": tags,
                    "Attachments": attachments, "State": "in-use" if self.device else "available"}
            return 0, json.dumps({"Volumes": [body]}), ""
        if command == "stop-instances":
            self.power_cut()
            return 0, json.dumps({"StoppingInstances": [{"InstanceId": INSTANCE}]}), ""
        if command == "start-instances":
            self.state = "pending"
            return 0, "{}", ""
        if command == "detach-volume":
            if argv[argv.index("--volume-id") + 1] != DATA_VOLUME or "--force" not in argv:
                return 1, "", "refused"
            self.device = False
            return 0, json.dumps({"State": "detaching"}), ""
        if command == "attach-volume":
            self.device = True
            return 0, json.dumps({"State": "attaching"}), ""
        if command == "wait":
            waiter = argv[3]
            self.advance(15)
            if waiter == "instance-running":
                self.boot_up()
            return 0, "", ""
        return 1, "", f"unexpected aws call {command}"

    def power_cut(self):
        if self.process:
            self.process.terminate()
        self.server, self.mounted, self.table, self.state = False, False, None, "stopped"
        for seq in self.lose_on_power_cut:
            self.db["agents"].pop(f"w-{self.writer_scenario}-{seq}", None)

    def boot_up(self):
        self.state, self.boots = "running", self.boots + 1
        self.boot = f"boot-{self.boots}"
        if self.enabled and self.device:
            self.table, self.mounted, self.server = "linear", True, True

    # ---- SSH ----

    def run(self, op, script, input=None, timeout=None, check=True):
        self.ssh_ops.append(op)
        if self.state != "running":
            result = (255, "", "ssh: connect to host 172.31.0.9 port 22: Connection timed out")
        else:
            self.advance(0.25)
            result = self.handle(op, script, input)
        if check and result[0]:
            raise harness.HarnessError(f"victim {op} failed ({result[0]}): {result[2]}")
        return result

    def stream(self, op, script, input):
        self.writer_scenario = shlex.split(script)[-2]
        self.process, self.writes, self.next_write = FakeProcess(), 0, self.t + self.interval
        return self.process

    def handle(self, op, script, input):
        ok = lambda out="": (0, out, "")  # noqa: E731
        if op == "facts":
            return ok("Linux\nx86_64\n6.8.0-1015-aws\n")
        if op == "boot-id":
            return ok(self.boot + "\n")
        if op == "installed":
            return 1, "", "missing"
        if op == "binaries":
            return ok("aa  /usr/local/bin/starlings-server\nbb  /usr/local/bin/starlingsctl\n")
        if op == "configure":
            self.system_token, self.enabled = input.strip(), True
            return ok()
        if op in {"trust", "read-anchor"}:
            return ok('{"key_id": "victim-backup-1"}\n')
        if op == "reset-data":
            if not self.device:
                return 1, "", "no device"
            self.table, self.mounted, self.server, self.db = "linear", True, False, None
            return ok("0 41943040 linear 259:1 0\n---\nFilesystem features: has_journal extent\n"
                      "Block size: 4096\n---\next4 rw,relatime\n")
        if op == "start":
            if self.mounted:
                if self.db is None:
                    self.installations += 1
                    self.db = {"installation": f"install-{self.installations}", "agents": {}, "keys": {}}
                self.server = True
            return ok()
        if op in {"kill", "torn-readback", "device-cleanup"}:
            self.server = False
            if op == "torn-readback":
                self.table = "linear"
                return ok("table: 0 41943040 linear 259:1 0\nfsck_exit=4\nmounted=1\naa  starlings.db\n")
            if op == "device-cleanup":
                self.mounted, self.table = False, None
                return ok("nvme1n1 vol0root\n")
            return ok()
        if op == "flakey-on":
            self.table = "flakey"
            return ok("0 41943040 flakey 259:1 0 0 3600 1 drop_writes\n")
        if op == "device":
            return (0 if self.device else 1), "", ""
        if op == "unclean-records":
            if self.graceful_stop:
                return ok("marker=present\n---\n\n---\n\n---\n3\n")
            return ok("marker=absent\n---\nsystem.journal corrupted or uncleanly shut down, renaming and replacing.\n"
                      "---\nEXT4-fs (dm-0): recovery complete\n---\n0\n")
        if op == "put":
            self.files[shlex.split(script)[-1]] = input
            return ok()
        if op == "ctl":
            return self.ctl(script, input)
        return ok()

    def snapshot(self):
        return copy.deepcopy(self.db)

    def manifest(self, snapshot):
        digest = hashlib.sha256(json.dumps(snapshot, sort_keys=True).encode()).hexdigest()
        return {"installation_id": snapshot["installation"], "sha256": digest}

    def ctl(self, script, input):
        tokens = shlex.split(script.splitlines()[-1])
        args = tokens[tokens.index(harness.CTL) + 1:]
        if args[:2] == ["--addr", harness.ADDR]:
            args = args[2:]
        tenant = None
        if args[0] == "--tenant":
            tenant, args = args[1], args[2:]
        command, rest = args[0], args[1:]
        offline = {"backup-anchor-create", "backup-remote-publish", "backup-remote-fetch",
                   "backup-disaster-recover", "backup-verify"}
        if command in offline:
            return self.offline(command, rest)
        if not (self.server and self.mounted and self.device):
            return 1, "", "starlingsctl: could not connect"
        token = input.strip()
        caller = "system" if token == self.system_token else self.db["keys"].get(token)
        if caller is None:
            return 1, "", "starlingsctl: authentication failed"
        agents = self.db["agents"]
        if command == "tenant-create":
            return 0, json.dumps({"id": f"tenant-{rest[0]}"}), ""
        if command == "user-create":
            return 0, json.dumps({"id": f"user-{tenant}"}), ""
        if command == "api-key-issue":
            key = f"ak_{tenant}"
            self.db["keys"][key] = tenant.removeprefix("tenant-")
            return 0, key + "\n", "Store this API key securely; it is shown once"
        if command == "create":
            agents[rest[0]] = (f"id-{rest[0]}", caller)
            return 0, json.dumps({"id": f"id-{rest[0]}"}), ""
        if command == "list":
            visible = [(i, n) for n, (i, owner) in agents.items()
                       if caller in {"system", owner} or (self.leak and caller == "beta")]
            return 0, "".join(f"{i}\tRunning\t{n}\n" for i, n in visible), ""
        if command == "capabilities":
            owner = next(o for i, o in agents.values() if i == rest[0])
            return (0, "{}", "") if caller in {"system", owner} else (1, "", "AuthorizationDenied")
        if command == "gate-stats":
            return 0, json.dumps({"denied_capability": self.denied_capability}), ""
        if command == "vfs-open":
            return 0, json.dumps({"id": "handle-1", "path": rest[1]}), ""
        if command == "vfs-invoke":
            self.denied_capability += 1
            return 1, "", "starlingsctl: kernel PermissionDenied error: missing capability 0x10 (EPERM)"
        if command == "vfs-close":
            return 0, '{"closed": true}', ""
        if command == "backup-create":
            if self.busy_once:
                self.busy_once = False
                return 1, "", f"starlingsctl: kernel Internal error: {harness.BUSY_BACKUP}"
            self.backups[f"{rest[0]}/{rest[1]}"] = self.snapshot()
            return 0, json.dumps(self.manifest(self.db)), ""
        return 1, "", f"unexpected command {command}"

    def offline(self, command, rest):
        if command == "backup-anchor-create":
            return 0, json.dumps({"installation_id": self.backups[rest[0]]["installation"]}), ""
        if command == "backup-remote-publish":
            assert "--confirm-compliance-lock" in rest and "--storage-key" in rest
            snapshot = self.backups[rest[0]]
            self.s3[rest[5]] = snapshot
            return 0, json.dumps({"manifest": self.manifest(snapshot), "objects": [{"version_id": "v1"}]}), ""
        if command == "backup-remote-fetch":
            prefix, receipt, destination = rest[2], rest[3], rest[4]
            if receipt not in self.files or not self.mounted:
                return 1, "", "receipt or destination unavailable"
            self.fetched[destination] = copy.deepcopy(self.s3[prefix])
            return 0, json.dumps({"manifest": self.manifest(self.s3[prefix]), "downloaded_bytes": 1}), ""
        if command == "backup-disaster-recover":
            if self.server:
                return 1, "", "storage lease is held"
            self.db = copy.deepcopy(self.fetched[rest[0]])
            manifest = self.manifest(self.db)
            return 0, json.dumps({"restore": {"manifest": manifest}, "persisted_agent_count": len(self.db["agents"]),
                                  "enforcement_rearmed": True}), ""
        if command == "backup-verify":
            snapshot = self.backups.get(rest[0]) or self.fetched.get(rest[0])
            return 0, json.dumps(self.manifest(snapshot)), ""
        return 1, "", "unexpected"


class FakeClock:
    def __init__(self, world):
        self.world = world

    def now(self):
        return self.world.now()

    def sleep(self, seconds):
        self.world.advance(seconds)


def args(evidence):
    return ["--victim-instance-id", INSTANCE, "--data-volume-id", DATA_VOLUME, "--ssh-key", "/nonexistent/key",
            "--bucket", "starlings-ci-qualification-1", "--release-candidate", RC, "--environment-id", ENVIRONMENT,
            "--operator-id", "operator-1", "--evidence-dir", str(evidence), "--exercise-id", "storage-exercise-1"]


def run_exercise(world, evidence):
    clock = FakeClock(world)
    with contextlib.redirect_stdout(io.StringIO()):
        return harness.main(args(evidence), ec2=harness.Ec2("us-east-1", runner=world.aws), ssh=world,
                            clock=clock, source={"commit": COMMIT, "dirty": False}, archive=b"source")


def placeholder_review(observation_path, observation):
    """Only lets the validator run; the real review is independent and out of the harness's scope."""
    ended = datetime.fromisoformat(observation["exercise"]["ended_at"].replace("Z", "+00:00"))
    return {
        "schema_version": 1, "qualification_class": spq.REVIEW_CLASS, "release_candidate": RC,
        "source": {"commit": COMMIT, "dirty": False}, "environment_id": ENVIRONMENT,
        "profile_id": spq.SUPPORTED_PROFILE_ID,
        "observation_sha256": hashlib.sha256(observation_path.read_bytes()).hexdigest(),
        "reviewer_id": "reviewer-9", "reviewed_at": (ended + timedelta(hours=1)).isoformat().replace("+00:00", "Z"),
        "decision": "approved", "review_attestation_sha256": "e" * 64, "scenario_ids": list(spq.SCENARIO_IDS),
        "checks": {check: True for check in spq.REVIEW_CHECK_IDS}, "open_findings": [],
    }


class HarnessExerciseTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory()
        self.evidence = Path(self.temp.name) / "evidence"

    def tearDown(self):
        self.temp.cleanup()

    def exercise(self, **world_options):
        world = World(**world_options)
        self.assertEqual(run_exercise(world, self.evidence), 0)
        observation_path = self.evidence / "storage-observation.json"
        observation = json.loads(observation_path.read_text())
        review_path = Path(self.temp.name) / "review.json"
        review_path.write_text(json.dumps(placeholder_review(observation_path, observation)))
        report = spq.evaluate(observation_path, review_path, expected_commit=COMMIT,
                              expected_environment=ENVIRONMENT, release_candidate=RC)
        return world, observation, report

    def test_observation_passes_the_validator_schema_and_every_scenario_check(self):
        world, observation, report = self.exercise()
        self.assertTrue(report["destructive_storage_profile_completed"], report["scenarios"])
        self.assertEqual([s["scenario_id"] for s in report["scenarios"]], list(spq.SCENARIO_IDS))
        self.assertEqual([s["fault_mechanism"] for s in report["scenarios"]],
                         ["out_of_band_power_cut", "block_level_torn_write", "storage_device_detached"])
        self.assertEqual([s["recovery_source"] for s in observation["scenarios"]],
                         ["local-journal", "immutable-remote-backup", "immutable-remote-backup"])
        for scenario in report["scenarios"]:
            self.assertTrue(all(scenario["checks"].values()), scenario)
            self.assertLessEqual(scenario["rpo_seconds"], spq.TARGET_RPO_SECONDS)
            self.assertLessEqual(scenario["rto_seconds"], spq.TARGET_RTO_SECONDS)
        self.assertEqual(observation["environment"]["storage_stack_id"], "aws-ebs-gp3-nvme-dm-linear-ext4")
        self.assertEqual(observation["exercise"]["harness_id"], harness.HARNESS_ID)
        for entry in observation["scenarios"]:
            raw = (self.evidence / "raw" / f"{entry['scenario_id']}.json").read_bytes()
            self.assertEqual(entry["evidence_sha256"], hashlib.sha256(raw).hexdigest())
            self.assertNotIn(world.system_token, raw.decode())
            self.assertNotIn("ak_tenant", raw.decode())

    def test_power_cut_bypasses_the_os_and_detach_targets_only_the_data_volume(self):
        world, _, _ = self.exercise()
        calls = [argv for argv in world.aws_calls if "--dry-run" not in argv]
        stop = next(argv for argv in calls if argv[2] == "stop-instances")
        self.assertIn("--skip-os-shutdown", stop)
        self.assertIn("--force", stop)
        detach = next(argv for argv in calls if argv[2] == "detach-volume")
        self.assertEqual(detach[detach.index("--volume-id") + 1], DATA_VOLUME)
        self.assertIn("--force", detach)
        self.assertFalse(any(ROOT_VOLUME in argv for argv in calls if argv[2] in {"detach-volume", "attach-volume"}))
        ops = world.ssh_ops
        self.assertLess(ops.index("flakey-on"), ops.index("torn-readback"))

    def test_power_loss_recovers_every_acknowledged_write_from_the_local_journal(self):
        _, _, report = self.exercise()
        raw = json.loads((self.evidence / "raw" / "host-power-loss.json").read_text())
        self.assertEqual(raw["acknowledged_before_fault_missing"], [])
        self.assertTrue(raw["immutable_remote_backup_verified"]["verified"])
        self.assertTrue(raw["recovery"]["boot_id_changed"])
        self.assertLessEqual(report["scenarios"][0]["rpo_seconds"], 1)

    def test_torn_write_loses_writes_acknowledged_during_the_fault(self):
        _, observation, report = self.exercise()
        raw = json.loads((self.evidence / "raw" / "torn-write.json").read_text())
        self.assertTrue(raw["recovery"]["acknowledged_during_fault"])
        self.assertEqual(raw["recovery"]["acknowledged_during_fault"], raw["recovery"]["acknowledged_during_fault_lost"])
        self.assertIn("drop_writes", raw["recovery"]["fault_table"])
        self.assertTrue(observation["scenarios"][1]["expected_fault_observed"])
        self.assertGreater(report["scenarios"][1]["rpo_seconds"], 20)  # writes after the backup are gone

    def test_graceful_stop_is_not_reported_as_a_power_cut(self):
        _, observation, report = self.exercise(graceful_stop=True)
        self.assertFalse(observation["scenarios"][0]["expected_fault_observed"])
        self.assertFalse(report["destructive_storage_profile_completed"])
        self.assertEqual(report["failed_scenarios"], ["host-power-loss"])

    def test_a_lost_acknowledged_write_ends_the_recovered_prefix(self):
        world, observation, _ = self.exercise(lose_on_power_cut=[5])
        raw = json.loads((self.evidence / "raw" / "host-power-loss.json").read_text())
        self.assertEqual(raw["acknowledged_before_fault_missing"], [5])
        acked = dict(raw["workload"]["acknowledged"])
        self.assertEqual(observation["scenarios"][0]["newest_recovered_write_at"], harness.rfc3339(acked[4]))

    def test_tenant_leak_is_counted(self):
        _, observation, report = self.exercise(leak=True)
        self.assertTrue(all(s["unexpected_tenant_accesses"] > 0 for s in observation["scenarios"]))
        self.assertFalse(report["destructive_storage_profile_completed"])

    def test_missing_controller_permission_stops_before_any_fault(self):
        world = World(deny={"detach-volume"})
        with self.assertRaisesRegex(harness.HarnessError, "detach-volume"):
            run_exercise(world, self.evidence)
        self.assertFalse(any(argv[2] == "stop-instances" and "--dry-run" not in argv for argv in world.aws_calls))
        self.assertFalse((self.evidence / "storage-observation.json").exists())


class HarnessUnitTests(unittest.TestCase):
    def test_timestamps_are_whole_utc_seconds(self):
        self.assertEqual(harness.rfc3339(1_780_000_000.9), "2026-05-28T20:26:40Z")
        self.assertEqual(harness.rfc3339(1_780_000_000.1, ceil=True), "2026-05-28T20:26:41Z")

    def test_ssh_keeps_secrets_off_the_command_line(self):
        ssh = harness.Ssh("172.31.0.9", "ubuntu", Path("/k"), Path("/kh"))
        argv = ssh.argv(harness.ctl_script(["list"]))
        self.assertIn("BatchMode=yes", argv)
        self.assertEqual(argv[-2], "ubuntu@172.31.0.9")
        self.assertTrue(argv[-1].startswith("sudo bash -euo pipefail -c "))
        self.assertIn("read -r STARLINGS_SERVER_TOKEN", argv[-1])
        s3 = harness.ctl_script(["backup-remote-fetch", "x"], token=False, s3=True)
        self.assertIn("--preserve-env=AWS_ACCESS_KEY_ID,AWS_SECRET_ACCESS_KEY,AWS_SESSION_TOKEN", s3)
        self.assertTrue(s3.startswith('eval "$(/usr/local/sbin/starlings-s3-env)"'))

    def test_device_path_uses_the_ebs_nvme_serial(self):
        self.assertEqual(harness.device_path("vol-0abc"), "/dev/disk/by-id/nvme-Amazon_Elastic_Block_Store_vol0abc")

    def test_evidence_must_stay_outside_the_checkout(self):
        with self.assertRaisesRegex(harness.HarnessError, "outside"):
            harness.prepare_evidence_dir(SCRIPT.parents[1] / "target" / "evidence")
        with self.assertRaisesRegex(harness.HarnessError, "absolute"):
            harness.prepare_evidence_dir(Path("relative"))

    def test_self_check_rejects_out_of_order_scenarios(self):
        start = datetime(2026, 5, 28, tzinfo=timezone.utc)
        stamp = lambda s: (start + timedelta(seconds=s)).isoformat().replace("+00:00", "Z")  # noqa: E731
        entries = []
        for index, scenario in enumerate(reversed(spq.SCENARIO_IDS)):
            entries.append({
                "scenario_id": scenario, "started_at": stamp(10), "last_acknowledged_write_at": stamp(20),
                "fault_injected_at": stamp(30), "recovery_started_at": stamp(40),
                "newest_recovered_write_at": stamp(15), "service_healthy_at": stamp(50),
                "fault_mechanism": harness.MECHANISMS[scenario],
                "recovery_source": "immutable-remote-backup" if scenario != "host-power-loss" else "local-journal",
                "pre_fault_boot_id_sha256": "1" * 64, "post_recovery_boot_id_sha256": "2" * 64,
                "expected_fault_observed": True, "sqlite_quick_check": "ok", "installation_identity_verified": True,
                "recovery_artifact_verified": True, "enforcement_rearmed": True, "unexpected_tenant_accesses": 0,
                "evidence_sha256": "3" * 64})
        observation = {"exercise": {"started_at": stamp(0), "ended_at": stamp(100), "exercise_id": "e-1",
                                    "operator_id": "operator-1", "harness_id": harness.HARNESS_ID},
                       "environment": {"environment_id": ENVIRONMENT, "storage_stack_id": "aws-ebs-gp3",
                                       "object_store_service_id": "aws-s3"},
                       "scenarios": entries}
        with self.assertRaisesRegex(harness.HarnessError, "order"):
            harness.self_check(observation)

    def test_provisioning_files_are_well_formed(self):
        storage = SCRIPT.parent / "aws" / "storage"
        for name in ("controller-policy.json", "victim-policy.json", "ec2-trust.json", "victim.json"):
            json.loads((storage / name).read_text())
        policy = json.loads((storage / "controller-policy.json").read_text())
        allowed = {a for s in policy["Statement"] if s["Effect"] == "Allow"
                   for a in ([s["Action"]] if isinstance(s["Action"], str) else s["Action"])}
        self.assertNotIn("ec2:CreateTags", allowed)
        self.assertNotIn("ec2:TerminateInstances", allowed)
        self.assertIn("ec2:StopInstances", allowed)
        cloud_init = (storage / "victim-cloud-init.sh").read_text()
        self.assertTrue(cloud_init.startswith("#!/bin/bash\nset -euxo pipefail\n"))
        self.assertIn("@CONTROLLER_SSH_PUBKEY@", cloud_init)


if __name__ == "__main__":
    unittest.main()
