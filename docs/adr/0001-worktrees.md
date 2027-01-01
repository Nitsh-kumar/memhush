# Isolate parallel work with Git worktrees

Each writer starts on a dedicated task branch at a common commit. Keep shared changes with one coordinator and recheck the integrated result. Worktrees prevent accidental checkout collisions. They share Git metadata and OS privileges and provide no security isolation.
