# linux-tests 失败复现（ext4 回环盘，2027-01-01 沙箱）

对象：run 52991536782（受测 a5f9a22a）linux-tests 作业中 `vm-library reconnect::tests::v2_scan_replace_rolls_back_as_a_unit` 失败（`reconnect.rs:711` 的 `scan_source(..).is_err()` 不成立；69 过 1 败 2 忽略）。CI 原文见 `../linux/cargo-test-excerpt.log`。

沙箱 aarch64，Rust 1.101.0，vm-library 源码与 a5f9a22a 相同（未改开发副本）。在 1 GiB ext4 回环盘上设 `TMPDIR`：

| 条件 | 结果 |
|---|---|
| Python 删后同名新建 200 次（ext4） | 200/200 复用同一 inode |
| 原测试单项 10 次，ext4 | 0 过 10 败，失败位置与 CI 相同（`single-unpatched-ext4-run1.log`） |
| 原测试单项 10 次，工作区文件系统 | 10 过 0 败 |
| 原 vm-library 全量，ext4 | 69 过 1 败 2 忽略，与 CI 数字完全相同（`full-unpatched-ext4.log`） |
| 原 vm-library 全量，/tmp（overlay） | 70 过 0 败 2 忽略（`full-unpatched-overlay.log`） |
| 建议修法（`v2-test-fix-proposal.diff`，只改测试）单项 10 次，ext4 / 工作区 | 10/10、10/10 |
| 建议修法全量，ext4 / overlay | 70 过 0 败 2 忽略 / 70 过 0 败 2 忽略 |

结论：ext4 把刚释放的 inode 立刻分配给同名新文件 → `file_identity`（dev, ino）不变；首次扫描时文件不足 8 秒（`STABLE_MS`），库里状态是 recording，内容签名分支要求 `status != "recording"` 不成立 → 扫描走「同一文件内容变化」分支，不更新 `superseded_by`，触发器不触发，扫描成功，断言失败。修法补丁只用于验证，**没有提交**（第七轮修复循环已用满）。复跑：`repro.sh <vm-library 测试二进制>`。
