"""SEC-01 checks against a real daemon with a synthetic private directory."""
import json
import os
from pathlib import Path
import socket
import stat
import subprocess
import tempfile
import time
import unittest


class SocketBoundary(unittest.TestCase):
    def setUp(self):
        directory = tempfile.TemporaryDirectory(dir="/tmp")
        self.addCleanup(directory.cleanup)
        self.root = Path(directory.name).resolve()
        self.path = self.root / "test.sock"
        self.binary = Path(os.environ.get("CARGO_TARGET_DIR", "target")).resolve() / "debug/memhush-daemon"

    def launch(self):
        env = dict(os.environ, MEMHUSH_SOCKET=str(self.path))
        env.pop("MEMHUSH_KEYCHAIN", None)
        process = subprocess.Popen(
            [self.binary], env=env,
            stdout=subprocess.PIPE, stderr=subprocess.PIPE, umask=0o022,
        )
        self.addCleanup(self.stop, process)
        return process

    def stop(self, process):
        if process.poll() is None:
            process.kill()
        for stream in process.communicate(timeout=3):
            self.assertNotIn(os.fsencode(self.root), stream)

    def healthy(self, process):
        for _ in range(150):
            self.assertIsNone(process.poll(), "daemon exited before health check")
            with socket.socket(socket.AF_UNIX) as client:
                client.settimeout(2)
                try:
                    client.connect(str(self.path))
                except (FileNotFoundError, ConnectionRefusedError):
                    time.sleep(0.02)
                    continue
                client.sendall(b'{"v":1,"id":"probe","method":"memory.health","params":{}}\n')
                with client.makefile() as replies:
                    self.assertEqual(json.loads(replies.readline()), {
                        "v": 1, "id": "probe", "ok": True, "result": {"v": 1, "locked": True}
                    })
                return
        self.fail("daemon never became ready")

    def test_socket_is_owner_only(self):
        self.healthy(self.launch())
        self.assertEqual(stat.S_IMODE(self.path.stat().st_mode), 0o600)

    def denied(self):
        process = self.launch()
        self.assertNotEqual(process.wait(timeout=2), 0)

    def test_rejects_permissive_directory(self):
        self.root.chmod(0o755)
        self.denied()
        self.assertFalse(self.path.exists())

    def test_rejects_symlinked_directory(self):
        (self.root / "alias").symlink_to(self.root)
        self.path = self.root / "alias" / "test.sock"
        self.denied()
        self.assertFalse(self.path.exists())

    def test_exclusive_instance_and_restart_after_kill(self):
        first = self.launch()
        self.healthy(first)
        self.denied()
        self.healthy(first)
        first.kill()
        first.wait(timeout=3)
        self.healthy(self.launch())

    def test_existing_regular_file_is_preserved(self):
        self.path.write_bytes(b"synthetic")
        self.path.chmod(0o600)
        self.denied()
        self.assertEqual(self.path.read_bytes(), b"synthetic")

    def test_does_not_replace_symlink_or_unsafe_socket(self):
        target = self.root / "other.sock"
        with socket.socket(socket.AF_UNIX) as other:
            other.bind(str(target))
        target.chmod(0o600)
        self.path.symlink_to(target)
        self.denied()
        self.assertTrue(self.path.is_symlink())
        self.path.unlink()
        target.rename(self.path)
        self.path.chmod(0o666)
        self.denied()
        self.assertEqual(stat.S_IMODE(self.path.stat().st_mode), 0o666)

    def test_exclusive_lock_covers_other_socket_names(self):
        first = self.launch()
        self.healthy(first)
        self.path = self.root / "second.sock"
        self.denied()
        self.assertFalse(self.path.exists())

    def test_unrelated_listener_is_preserved(self):
        with socket.socket(socket.AF_UNIX) as other:
            other.bind(str(self.path))
            self.path.chmod(0o600)
            other.listen(4)
            inode = self.path.stat().st_ino
            self.denied()
            self.assertEqual(self.path.stat().st_ino, inode)
            with socket.socket(socket.AF_UNIX) as client:
                client.settimeout(2)
                client.connect(str(self.path))

    def request(self, **overrides):
        request = {"id": "denial", "v": 1, "method": "memory.health", "params": {}}
        request.update(overrides)
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(2)
            client.connect(str(self.path))
            client.sendall(json.dumps(request).encode() + b"\n")
            with client.makefile() as replies:
                return json.loads(replies.readline())

    def test_rejects_unknown_fields_and_versions_without_echoing_input(self):
        self.healthy(self.launch())
        for fields, code in [
            ({"root": "synthetic"}, "invalid"),
            ({"params": {"text": "synthetic"}}, "invalid"),
            ({"v": 2}, "unsupported_version"),
        ]:
            with self.subTest(code=code):
                self.assertEqual(self.request(**fields), {
                    "id": "denial", "v": 1, "ok": False, "error": {"code": code}
                })

    def test_rejects_replaceable_ancestor(self):
        shared = self.root / "shared"
        shared.mkdir()
        shared.chmod(0o777)
        private = shared / "private"
        private.mkdir(mode=0o700)
        self.path = private / "test.sock"
        self.denied()
        self.assertFalse(self.path.exists())

    def test_multiple_frames_on_one_connection(self):
        self.healthy(self.launch())
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(2)
            client.connect(str(self.path))
            frames = [
                json.dumps({"v": 1, "id": name, "method": "memory.health", "params": {}}).encode()
                for name in ("one", "two")
            ]
            client.sendall(b"\n".join(frames) + b"\n")
            with client.makefile() as replies:
                for name in ("one", "two"):
                    self.assertEqual(json.loads(replies.readline()), {
                        "v": 1, "id": name, "ok": True, "result": {"v": 1, "locked": True}
                    })

    def test_partial_frame_does_not_block_another_client(self):
        process = self.launch()
        self.healthy(process)
        with socket.socket(socket.AF_UNIX) as stalled:
            stalled.connect(str(self.path))
            stalled.sendall(b'{')
            self.healthy(process)

    def exchange_bytes(self, frame):
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(2)
            client.connect(str(self.path))
            client.sendall(frame)
            client.shutdown(socket.SHUT_WR)
            with client.makefile("rb") as replies:
                return replies.read()

    def test_frame_boundary_and_invalid_encodings(self):
        self.healthy(self.launch())
        health = b'{"v":1,"id":"edge","method":"memory.health","params":{}}'
        valid = health.ljust(65535) + b"\n"
        self.assertEqual(json.loads(self.exchange_bytes(valid)), {
            "v": 1, "id": "edge", "ok": True, "result": {"v": 1, "locked": True}
        })
        for bad in (b" " + valid, health, b"\xff\n", b"{\n"):
            self.assertEqual(self.exchange_bytes(bad), b"")

    def test_response_cannot_exceed_frame_budget(self):
        self.healthy(self.launch())
        health = b'{"v":1,"id":"","method":"memory.health","params":{}}\n'
        frame = health.replace(b'""', b'"' + b"x" * (65536 - len(health)) + b'"')
        self.assertEqual(len(frame), 65536)
        self.assertEqual(self.exchange_bytes(frame), b"")

    def test_id_budget_counts_utf8_bytes(self):
        self.healthy(self.launch())
        accepted = "é" * 128
        self.assertEqual(self.request(id=accepted), {
            "v": 1, "id": accepted, "ok": True, "result": {"v": 1, "locked": True}
        })
        for invalid in ("", accepted + "x"):
            self.assertEqual(self.request(id=invalid), {
                "v": 1, "id": invalid, "ok": False, "error": {"code": "invalid"}
            })

    def test_partial_request_expires(self):
        process = self.launch()
        self.healthy(process)
        with socket.socket(socket.AF_UNIX) as client:
            client.settimeout(4)
            client.connect(str(self.path))
            client.sendall(b"{")
            self.assertEqual(client.recv(1), b"")
        self.healthy(process)

    def test_duplicate_methods_are_invalid(self):
        self.healthy(self.launch())
        frame = b'{"v":1,"id":"dup","method":"bad","method":"memory.health","params":{}}\n'
        self.assertEqual(json.loads(self.exchange_bytes(frame)), {
            "v": 1, "id": "dup", "ok": False, "error": {"code": "invalid"}
        })

    def test_positional_arrays_are_not_requests(self):
        self.healthy(self.launch())
        self.assertEqual(self.exchange_bytes(b'[1,"id","memory.health",{}]\n'), b"")

    def test_missing_keychain_keeps_daemon_locked(self):
        process = self.launch()
        self.healthy(process)
        self.assertEqual(self.request(method="admin.init", params={"accept_key_loss": True}), {
            "v": 1, "id": "denial", "ok": False, "error": {"code": "locked"}
        })
        self.assertFalse((self.root / "memory.db").exists())
        self.healthy(process)


class CliHealth(unittest.TestCase):
    def test_rejects_unsafe_socket_and_malformed_responses(self):
        cli = Path(os.environ.get("CARGO_TARGET_DIR", "target")).resolve() / "debug/memhush"
        with tempfile.TemporaryDirectory(dir="/tmp") as directory, socket.socket(socket.AF_UNIX) as server:
            path = Path(directory).resolve() / "synthetic-marker.sock"
            server.bind(str(path))
            server.listen()
            server.settimeout(3)
            env = dict(os.environ, MEMHUSH_SOCKET=str(path))
            path.chmod(0o666)
            denied = subprocess.run([cli, "doctor"], env=env, capture_output=True, timeout=3)
            self.assertEqual(denied.returncode, 1)
            path.chmod(0o600)
            for case in ["wrong-id", "oversize", "extra", "array", "wrong-version", "duplicate"]:
                with self.subTest(case=case), subprocess.Popen(
                    [cli, "doctor"], env=env, stdout=subprocess.PIPE, stderr=subprocess.PIPE
                ) as client:
                    with server.accept()[0] as connection:
                        connection.settimeout(3)
                        with connection.makefile() as reader:
                            request = json.loads(reader.readline())
                        self.assertEqual(request["method"], "memory.health")
                        reply = dict(v=1, id=request["id"], ok=True, result=dict(v=1, locked=True))
                        if case == "wrong-id":
                            reply["id"] = "synthetic-marker"
                        if case == "extra":
                            reply["result"]["private"] = "synthetic-marker"
                        if case == "array":
                            reply["result"] = [1, True]
                        if case == "wrong-version":
                            reply["v"] = 2
                        line = json.dumps(reply)
                        if case == "duplicate":
                            line = line.replace('"locked": true', '"locked": false, "locked": true')
                        if case == "oversize":
                            line = line.ljust(65536)
                        connection.sendall(line.encode())
                        try:
                            connection.sendall(b"\n")
                        except BrokenPipeError:
                            # A full frame without a newline already requires disconnect.
                            self.assertEqual(case, "oversize")
                    out, err = client.communicate(timeout=3)
                    self.assertEqual(client.returncode, 1)
                    self.assertEqual(out, b"")
                    self.assertNotIn(b"synthetic-marker", err)

    def test_declining_setup_never_contacts_daemon(self):
        cli = Path(os.environ.get("CARGO_TARGET_DIR", "target")).resolve() / "debug/memhush"
        with tempfile.TemporaryDirectory(dir="/tmp") as directory, socket.socket(socket.AF_UNIX) as server:
            path = Path(directory).resolve() / "setup.sock"
            project = path.parent / "synthetic-project\nspoof"
            project.mkdir()
            server.bind(str(path))
            server.listen()
            server.setblocking(False)
            path.chmod(0o600)
            for command in [[cli, "init"], [cli, "register", project]]:
                result = subprocess.run(command, input=b"no\n", env=dict(os.environ, MEMHUSH_SOCKET=str(path)),
                                        capture_output=True, timeout=3)
                self.assertEqual(result.returncode, 1)
                self.assertEqual(result.stdout, b"")
                self.assertIn(b"Cancelled", result.stderr)
                if command[1] == "register":
                    self.assertIn(br"synthetic-project\nspoof", result.stderr)
                    self.assertNotIn(b"synthetic-project\nspoof", result.stderr)
                with self.assertRaises(BlockingIOError):
                    server.accept()

    def test_register_rejects_invalid_project_receipt(self):
        cli = Path(os.environ.get("CARGO_TARGET_DIR", "target")).resolve() / "debug/memhush"
        with tempfile.TemporaryDirectory(dir="/tmp") as directory, socket.socket(socket.AF_UNIX) as server:
            root = Path(directory).resolve()
            path = root / "setup.sock"
            server.bind(str(path))
            server.listen()
            server.settimeout(3)
            path.chmod(0o600)
            with subprocess.Popen([cli, "register", root], env=dict(os.environ, MEMHUSH_SOCKET=str(path)),
                                  stdin=subprocess.PIPE, stdout=subprocess.PIPE, stderr=subprocess.PIPE) as client:
                client.stdin.write(b"yes\n")
                client.stdin.flush()
                with server.accept()[0] as connection:
                    connection.settimeout(3)
                    with connection.makefile() as reader:
                        request = json.loads(reader.readline())
                    reply = dict(v=1, id=request["id"], ok=True, result=dict(
                        canonical_root=str(root), generation=1, project_id="synthetic-invalid"))
                    connection.sendall(json.dumps(reply).encode() + b"\n")
                out, err = client.communicate(timeout=3)
                self.assertEqual(client.returncode, 1)
                self.assertEqual(out, b"")
                self.assertNotIn(b"synthetic-invalid", err)
                self.assertEqual(request["params"]["expected_root"], str(root))
