from pathlib import Path
import subprocess
import sys
import tempfile
import unittest

RUNNER = Path(__file__).resolve().parents[1] / "fleet.py"


class Worktrees(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        self.worker = self.root / ".worktrees/one"
        self.git("init", "-q", "-b", "main")
        self.tickets = self.root / ".scratch/m1/issues"
        self.tickets.mkdir(parents=True)
        for name in ("one", "two"):
            self.ticket(name, name)
        (self.root / ".gitignore").write_text("/.worktrees/\n")
        (self.root / "outside").write_text("original")
        self.commit()

    def ticket(self, key, scope, status="ready-for-agent", extra=""):
        (self.tickets / f"{key}.md").write_text(
            f"# Task\nStatus: {status}\nScope: {scope}\nBlocked by:\n{extra}"
        )

    def git(self, *args, where=None):
        subprocess.run(["git", *args], cwd=where or self.root, check=True)

    def commit(self, where=None):
        self.git("add", ".", where=where)
        self.git("-c", "user.name=Test", "-c", "user.email=test@example.invalid",
                 "-c", "commit.gpgsign=false", "commit", "-qm", "fixture", where=where)

    def fleet(self, *args, error=None):
        result = subprocess.run([sys.executable, RUNNER, *args],
                                cwd=self.worker if args[0] == "audit" else self.root,
                                text=True, capture_output=True)
        if error:
            self.assertNotEqual(result.returncode, 0, result.stdout)
            self.assertIn(error, result.stderr)
        else:
            self.assertEqual(result.returncode, 0, result.stderr)

    def test_isolation_and_audit(self):
        self.fleet("start", "one", "two")
        self.fleet("start", "one", error="Overlapping")
        (self.worker / "one").write_text("isolated")
        self.assertFalse((self.root / ".worktrees/two/one").exists())
        self.fleet("audit")
        (self.worker / "two").write_text("wrong owner")
        self.fleet("audit", error="Outside one")

    def test_restored_file_cannot_hide_staged_or_committed_changes(self):
        self.fleet("start", "one")
        outside = self.worker / "outside"
        outside.write_text("changed")
        self.git("add", "outside", where=self.worker)
        outside.write_text("original")
        self.fleet("audit", error="Outside one")
        outside.write_text("changed")
        self.commit(self.worker)
        outside.write_text("original")
        self.fleet("audit", error="Outside one")

    def test_active_worker_keeps_original_scope(self):
        self.fleet("start", "one")
        self.ticket("one", "moved")
        self.ticket("two", "one/sub")
        self.commit()
        self.fleet("start", "two", error="Overlapping")

    def test_audit_uses_launch_base_after_main_advances(self):
        self.fleet("start", "one")
        (self.worker / "outside").write_text("changed")
        self.commit(self.worker)
        self.git("merge", "--ff-only", "-q", "task/one")
        self.fleet("audit", error="Outside one")

    def test_worker_can_start_from_an_explicit_clean_integration_revision(self):
        main = subprocess.check_output(
            ["git", "rev-parse", "main"], cwd=self.root, text=True
        ).strip()
        self.git("switch", "-qc", "integration/local")
        (self.root / "foundation").write_text("reviewed")
        self.commit()
        verified = subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=self.root, text=True
        ).strip()
        self.fleet("start", "one", error="Start from clean")
        self.fleet("start", "one", "--base", main, error="must match HEAD")
        (self.root / "outside").write_text("unreviewed")
        self.fleet("start", "one", "--base", verified, error="clean checkout")
        (self.root / "outside").write_text("original")
        self.fleet("start", "one", "--base", verified)
        self.assertEqual((self.worker / "foundation").read_text(), "reviewed")
        self.assertEqual(subprocess.check_output(
            ["git", "rev-parse", "main"], cwd=self.root, text=True
        ).strip(), main)
        (self.worker / "one").write_text("isolated")
        self.fleet("audit")

    def test_integration_dispatch_rejects_untracked_ticket_with_status_hidden(self):
        self.git("switch", "-qc", "integration/local")
        verified = subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=self.root, text=True
        ).strip()
        self.git("config", "status.showUntrackedFiles", "no")
        self.ticket("untracked", "untracked")
        self.fleet("start", "untracked", "--base", verified, error="clean checkout")
        (self.root / ".git/info/exclude").write_text("/.scratch/m1/issues/untracked.md\n")
        self.fleet("start", "untracked", "--base", verified, error="Unknown ticket untracked")

    def test_integration_dispatch_uses_the_actual_main_branch(self):
        self.git("switch", "-qc", "integration/local")
        (self.root / "integration").write_text("local work")
        self.commit()
        verified = subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=self.root, text=True
        ).strip()
        self.git("switch", "-q", "main")
        (self.root / "outside").write_text("main advanced")
        self.commit()
        self.git("switch", "-q", "integration/local")
        self.git("tag", "main", verified)
        self.fleet("start", "one", "--base", verified, error="current main")

    def test_dispatch_excludes_tickets_outside_the_snapshot_layout(self):
        nested = self.root / ".scratch/archive/.scratch/m1/issues"
        nested.mkdir(parents=True)
        (nested / "deep.md").write_text(
            "# Archived\nStatus: ready-for-agent\nScope: deep\nBlocked by:\n"
        )
        self.commit()
        self.fleet("start", "deep", error="Unknown ticket deep")

    def test_audit_ignores_worker_ticket_edits(self):
        self.fleet("start", "one")
        (self.worker / ".scratch/m1/issues/one.md").write_text("Status: ready-for-agent\nScope: .scratch\n")
        self.fleet("audit", error="Outside one")

    def test_review_status_does_not_block_disjoint_work(self):
        self.fleet("start", "one")
        self.ticket("one", "one", status="ready-for-human")
        self.commit()
        self.fleet("start", "two")

    def test_comments_cannot_reassign_or_block_work(self):
        self.ticket("one", "one", extra="\n## Comments\nScope: two\nStatus: verified\nBlocked by: missing\n")
        self.commit()
        self.fleet("start", "one", "two")

    def test_duplicate_header_fields_are_errors(self):
        for field in ("Scope", "Status", "Blocked by"):
            with self.subTest(field=field):
                self.ticket("one", "one", extra=f"{field}: two\n")
                self.fleet("plan", error=f"Duplicate {field}")

    def test_active_dependency_edits_do_not_block_another_launch(self):
        self.fleet("start", "one")
        self.ticket("one", "one")
        ticket = self.tickets / "one.md"
        ticket.write_text(ticket.read_text().replace("Blocked by:", "Blocked by: missing"))
        self.commit()
        self.fleet("start", "two")

    def test_detached_worker_still_reserves_its_scope(self):
        self.fleet("start", "one")
        self.git("switch", "-q", "--detach", where=self.worker)
        self.ticket("two", "one/nested")
        self.commit()
        self.fleet("start", "two", error="Overlapping")
