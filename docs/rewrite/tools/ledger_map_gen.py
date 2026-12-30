# 生成 docs/rewrite/ledger-map.json：每个验收编号的必过子项（case_id）、是否需要人工/真机证据、环境硬限制、场景与设备。改映射改这里再运行。
import json
T=lambda c,n:f"TEST.{c}.{n}"
L=lambda n:T("vm-library",n); C=lambda n:T("vm-core",n); MD=lambda n:T("vm-media",n); J=lambda n:T("vm-jobs",n)
E=lambda *ids:[f"E2E.{i}" for i in ids]
M={}
def add(i, req=None, manual=None, blocked=None, deferred=False, scen='', dev='', ev=''):
    M[i]=dict(required=req or [], manual=manual, blocked=blocked, deferred=deferred, scenario=scen, device=dev, evidence=ev)
CI='GitHub windows-latest（无 GPU，WebView2，软件解码）'
add('VM-01', blocked='需要用户 185 条冻结库快照、四种画幅真实样本与隔离同机旧版基线；CI compare 作业只有空库对比', scen='冻结资料与同机测量', dev='隔离真机/虚拟机', ev='compare/')
add('VM-02', req=['UI.build']+E('R1.narrow_right_click','R1.wide_duration_and_controls'), manual='三名玩家无说明挑片与窄窗状态矩阵走查', scen='首页/时间线/模板/窄窗状态', dev='真机', ev='e2e-results.json + 人工走查记录')
add('VM-03', req=['PKG.build','PKG.install_dir','PKG.uninstall','PKG.old_version_untouched'], scen='干净环境安装运行卸载', dev=CI, ev='*-package/summary.json')
add('VM-04', req=['PRE.ffmpeg','VM-22.encoder_probe_ran','MED-03.output_stream','MED-05.av_sync_manual'], scen='随包 ffmpeg 能力与一次声画拼接', dev=CI, ev='*-media/media-cases.json（环境段列出版本与编码器）')
add('VM-05', req=['TEST.match01.match01_sequential_events','TEST.vm-library.aclos::tests::decrypt_and_parse_synthetic'], manual='MATCH-02 真机无旧版、无清单的新录像（LiveMatch 套件）', scen='合成来源 + 真实增量来源', dev='合成：CI；真实：真机', ev='cargo 逐条测试 + livematch.json')
add('VM-06', req=['PLAY-01.diag']+E('R1.stale_response_ABA','R1.load_failure_then_recover'), manual='用户点击计时、拖动、代理与 HEVC 降级矩阵（PLAY-01～04 真机）', scen='分段读取、首帧、快速切换', dev=CI+' + 真机', ev='play01-diag.json + e2e')
add('VM-07', req=['MED-01.stretch_circle_ratio','MED-01.native169_not_restretched','VM-07.quick_sar','MED-03.cut_indices','R8.verify_sar_and_seams'], manual='两种外部播放器回看对照', scen='真实拉伸、快速改比例、三段拼接', dev=CI, ev='media-cases.json')
add('VM-08', req=['MED-03.output_stream','PLAY-01.diag'], manual='原型评审：新录像、可见计时与原生回退判据需人工评审', scen='可安装原型评审', dev='真机', ev='')
add('VM-09', req=[L('db::tests::create_reopen_and_interrupted_migration'), L('legacy::tests::r5_interrupted_commit_rolls_back_everything')], scen='模式迁移中断与恢复、导入事务中断', dev=CI, ev='core.test.log')
R=lambda n:T("repro-round1",n)
add('VM-10', req=[R('r5_missing_path_row_shifts_fields'), R('r5_account_backfill_ignored'), L('legacy::tests::data01_manifest_twice_and_config'), L('legacy::tests::r5_missing_path_rows_do_not_shift_fields'), L('legacy::tests::r5_account_backfill_reimport_and_manual_priority'), L('legacy::tests::r5_interrupted_commit_rolls_back_everything')], scen='重复导入、缺路径行、补账号、中断', dev=CI, ev='core.test.log')
add('VM-11', req=[R('r6_replaced_file_inherits_favorite'), L('scan::tests::diff_scan_offline_rename_replace'), L('scan::tests::r6_overwrite_in_place_vs_continued_recording')], manual='真机移盘、录制完成与外接盘重连', scen='差异扫描、改名、换文件、续录、离线', dev=CI, ev='core.test.log')
add('VM-12', req=['TEST.match01.match01_sequential_events'], manual='MATCH-02/03 真机新录像、重启、断连恢复（LiveMatch 套件）', scen='账号隔离、对局关联、回放', dev='真机', ev='livematch.json')
add('VM-13', req=[L('search::tests::data04_terms'), L('search::tests::paging_stable_and_relocate'), L('scan::tests::name_kills_boundaries')], blocked='「三杀 芮娜」45 条复现需要 185 条冻结库', scen='组合词、分页、误判', dev=CI, ev='core.test.log')
add('VM-14', req=['BENCH.query_10k'], manual='失效封面重新生成与虚拟列表实片录屏', scen='虚拟列表、封面失败重试', dev='真机', ev='search10k.json')
add('VM-15', req=E('UI-02.delete_targets_highlight_only','UI-02.search_delete_edits_text')+[L('fileops::tests::r6_plan_snapshot_rechecked_before_apply')], scen='A→B 后 Delete 只针对 B、搜索框 Delete、确认后重核', dev=CI, ev='e2e + core.test.log')
add('VM-16', req=[L('fileops::tests::data05_fileops'), L('fileops::tests::r6_plan_snapshot_rechecked_before_apply')], manual='真机回收站与部分失败重试', scen='复制重名、部分失败、回收站不可用、引用保护', dev=CI, ev='core.test.log')
add('VM-17', req=E('R1.wide_duration_and_controls','R1.stale_response_ABA','R1.narrow_right_click','R4.hidden_library_paused','R4.no_playback_on_templates')+['PLAY-01.diag'], manual='PLAY-02 真机快速实点与可见首帧', scen='打开动作与播放状态机', dev=CI, ev='e2e + play01-diag.json')
add('VM-18', req=E('R1.autoplay_off','R1.wide_duration_and_controls','R4.hidden_library_paused'), manual='全屏、截图同秒不覆盖、连播在真实窗口复核', scen='全屏/截图/音量/倍速/循环/连播', dev='真机', ev='e2e')
add('VM-19', req=E('R1.export_range_8_to_18','R3.select_B_marks_B','R3.slow_resolve_discarded','R3.split_uses_selected_media')+['MED-02.g','MED-02.h',C('frame::tests::cfr_and_vfr')], manual='PLAY-03 真机跨 GOP 逐帧与代理回切', scen='源帧 PTS 定位与 I/O', dev=CI, ev='e2e + media-cases.json')
add('VM-20', req=[], manual='代理切换与缓存上限实测（未实现自动化）', scen='代理、缓存配额', dev='真机', ev='')
add('VM-21', req=[C('canvas::tests::r8_original_canvas_and_labels'), C('canvas::tests::native_16x9_not_restretched'), 'R8.original_nonsquare','R8.original_16x10_resized'] + E('R8.native_16x9_label'), manual='21:9 屏预览与成片构图对照', scen='统一画幅对象', dev=CI, ev='core.test.log + media-cases.json + e2e')
add('VM-22', req=['VM-22.encoder_probe_ran','MED-06.encoder_failure'], manual='NVENC/AMF/QSV/MF 真机实测', scen='编码器试跑与回退', dev=CI+'（只有 libx264）', ev='media-cases.json')
add('VM-23', req=['MED-06.cancel','MED-06.disk_full','MED-06.name_conflict','MED-06.missing_source','MED-06.sources_untouched',MD('export::tests::commit_never_overwrites'),J('tests::lifecycle')], manual='强制关闭后识别未完成任务（真机）', scen='取消、盘满、重名、临时文件', dev=CI, ev='media-cases.json')
add('VM-24', req=E('R1.wide_duration_and_controls','R1.export_range_8_to_18')+['MED-01.single_stretch_a','MED-01.single_stretch_b'], manual='安装版从首页真实导出 10 秒成片回放', scen='单片快剪', dev='真机', ev='e2e + media-cases.json')
add('VM-25', req=E('R2.cancel_keeps_window','R2.esc_keeps_window','R2.disk_full_keeps_window','R2.unwritable_keeps_window','R2.stale_save_keeps_window','R2.save_then_destroy','R2.discard_needs_confirm','R7.autosave_error_visible','R7.recovery_choices')+[C('project::tests::parse_sample_and_roundtrip'),C('project::tests::unknown_fields_and_big_pts_preserved')], manual='重启恢复草稿、另存、单素材重连（真实窗口）', scen='工程格式、关闭保护、自动保存', dev=CI, ev='e2e + core.test.log')
add('VM-26', req=[C('edit::tests::edits_undo_back_to_original'),C('edit::tests::locked_segments_protected'),C('edit::tests::invalid_edit_keeps_project')]+E('R3.select_B_marks_B','R3.split_uses_selected_media','R4.timeline_stops_at_out'), manual='真实窗口拖排与波形', scen='单轨编辑与撤销', dev=CI, ev='core.test.log + e2e')
add('VM-27', req=['MED-03.cut_indices','MED-03.silence_frames','MED-03.audio_frames_pre_encode','MED-05.av_sync_manual',C('plan::tests::cumulative_rounding_not_per_segment')], scen='时间基映射、静音补齐、拼接', dev=CI, ev='media-cases.json')
add('VM-28', req=E('R4.seam_preview_stops')+['MED-05.no_residual_in_silence'], manual='接缝短预览缓存失效与无残音（真实窗口试听）', scen='接缝预览', dev=CI, ev='e2e')
add('VM-29', req=[C('template::tests::kills18_matches_expected'),C('template::tests::locked_kept_and_missing_reported'),C('template::tests::no_anchor_is_pending_not_invented'),'MED-04.template_18s'], manual='UI-05 模板页锁定、候选不足与补选（真实窗口）', scen='三种模板', dev=CI, ev='core.test.log + media-cases.json')
add('VM-30', req=['B6.variant_29s','B6.original_unchanged','MED-04.template_18s'], manual='模板重跑另存不覆盖与预览一致（真实窗口）', scen='手动与模板共用工程', dev=CI, ev='media-cases.json')
add('VM-31', req=[L('fileops::tests::r6_plan_snapshot_rechecked_before_apply')], manual='重复文件界面与五杀/收藏默认保护真机复核', scen='重复对照与清理建议', dev=CI, ev='core.test.log')
add('VM-32', blocked='185、1000、10000 三种规模全套数据需要冻结库与真机', req=['BENCH.query_10k'], scen='三种规模对照', dev='真机', ev='')
add('VM-33', req=['PKG.install_dir','PERF-01.idle_ci','PERF-02.ci','PERF-03.ci'], manual='优化前后体积拆分与真机三轮负载', scen='依赖精简与并发调优', dev=CI, ev='perf01-idle.json + perf02-memory.json')
add('VM-34', blocked='升级/降级/断电回退演练需要真机或隔离虚拟机手动执行', req=['PKG.old_version_untouched','PKG.uninstall'], scen='安装升级降级卸载', dev='真机', ev='')
add('VM-35', manual='设备矩阵与两轮真实试用', scen='Beta 试用', dev='真机', ev='')
add('VM-36', manual='默认版本切换评审（需全部关键项与两轮试用）', scen='切换评审', dev='人工', ev='')
for i in range(37,45): add(f'VM-{i}', deferred=True, ev='docs/rewrite/EXTENSIONS.md')
add('UI-01', req=E('R1.narrow_right_click','R1.wide_duration_and_controls'), manual='4 种尺寸 × 3 种缩放真机截图', scen='尺寸与缩放', dev='真机', ev='')
add('UI-02', req=E('UI-02.delete_targets_highlight_only','UI-02.search_delete_edits_text','R1.stale_response_ABA'), manual='真实窗口延迟首帧与 Enter', scen='播 A 选 B、Delete 冻结对象', dev=CI, ev='e2e')
add('UI-03', req=E('R1.narrow_right_click'), manual='Esc 回原列表位置、隐藏选择批量确认（真实窗口）', scen='窄窗右键播放', dev=CI, ev='e2e')
add('UI-04', req=E('R3.select_B_marks_B','R3.split_uses_selected_media','R1.export_range_8_to_18'), manual='4:3/16:9 对照、撤销重排、保存重开（真实窗口）', scen='逐帧定界转工作台', dev=CI, ev='e2e')
add('UI-05', req=[C('template::tests::locked_kept_and_missing_reported')], manual='模板页锁定第二段、移除候选、补选（真实窗口）', scen='模板锁定与补选', dev='真机', ev='')
add('UI-06', req=['MED-06.cancel','MED-06.disk_full'], manual='真实窗口双击提交、取消、盘满、重试', scen='导出提交与失败', dev='真机', ev='')
add('DATA-01', req=[L('legacy::tests::data01_manifest_twice_and_config'),L('legacy::tests::r5_missing_path_rows_do_not_shift_fields'),L('legacy::tests::r5_account_backfill_reimport_and_manual_priority')], scen='清单重复导入、坏行、账号补全、手工 0', dev=CI, ev='core.test.log')
add('DATA-02', req=['TEST.match01.match01_sequential_events',L('aclos::tests::decrypt_and_parse_synthetic')], scen='同场两账号三片（合成）', dev=CI, ev='core.test.log')
add('DATA-03', req=[R('r6_replaced_file_inherits_favorite'), L('scan::tests::diff_scan_offline_rename_replace'),L('scan::tests::r6_overwrite_in_place_vs_continued_recording')], scen='改名、同路径替换、续录、断开重连、取消', dev=CI, ev='core.test.log')
add('DATA-04', req=[L('search::tests::data04_terms'),L('search::tests::paging_stable_and_relocate')], blocked='185 条冻结快照 45 条复现需要用户库', scen='组合词、分页、乱序回包', dev=CI, ev='core.test.log')
add('DATA-05', req=[R('r6_plan_executes_on_swapped_file'), L('fileops::tests::data05_fileops'),L('fileops::tests::r6_plan_snapshot_rechecked_before_apply')], manual='真机回收站', scen='同名复制、确认后换文件、引用保护', dev=CI, ev='core.test.log')
add('DATA-06', req=[L('db::tests::create_reopen_and_interrupted_migration'),L('legacy::tests::r5_interrupted_commit_rolls_back_everything'),C('edit::tests::invalid_edit_keeps_project'),J('tests::lifecycle')], scen='迁移中断、旧修订、取消终态', dev=CI, ev='core.test.log')
for k,v in {'MED-01':['MED-01.stretch_circle_ratio','MED-01.native169_not_restretched','MED-01.four_corners','MED-01.contain_bars','MED-01.rotation','MED-01.nonsquare_once','R8.original_nonsquare','R8.original_16x10_resized'],
 'MED-02':['MED-02.g','MED-02.h'],'MED-03':['MED-03.audio_frames_pre_encode','MED-03.silence_frames','MED-03.output_stream','MED-03.every_frame_source','MED-03.cut_indices'],
 'MED-04':['MED-04.template_18s'],'MED-05':['MED-05.av_sync_manual','MED-05.no_residual_in_silence','MED-05.encoded_audio_length','MED-05.late_and_short_audio'],
 'MED-06':['MED-06.cancel','MED-06.disk_full','MED-06.missing_source','MED-06.encoder_failure','MED-06.name_conflict','MED-06.sources_untouched']}.items():
    man={'MED-01':'双外部播放器核对与 16:10/超宽屏实机','MED-02':'UI 实际选点（PLAY-03 真机）','MED-04':'模板重开、锁定、另存不覆盖（真实窗口）','MED-06':'进程中断后恢复草稿重试（真机）'}.get(k)
    add(k, req=v, manual=man, scen='Media 专项', dev=CI, ev='media-cases.json')
add('PLAY-01', req=['PLAY-01.diag'], manual='可见正确画面计时（录屏/外部采样），真实 SSD 原片', scen='10 段 × 5 轮', dev='真机', ev='play01-diag.json（诊断）')
add('PLAY-02', req=E('R1.stale_response_ABA'), manual='发布版快速实点 10 轮', scen='A→B→A 延迟注入', dev=CI, ev='e2e')
add('PLAY-03', req=['MED-02.g','MED-02.h']+E('R3.select_B_marks_B'), manual='真机跨关键帧逐帧与代理回切', scen='VFR/非零起点/120fps', dev='真机', ev='')
add('PLAY-04', manual='2 分钟录像在扫描与导出并发下的稳态播放（未自动化）', scen='稳态播放', dev='真机', ev='')
add('MATCH-01', req=['TEST.match01.match01_sequential_events'], scen='顺序事件投递（合成，不代表真实来源）', dev=CI, ev='core.test.log')
add('MATCH-02', req=['MATCH-02.fields','MATCH-02.latency','MATCH-02.same_match'], manual='真机新录一局（verify.ps1 -Suite LiveMatch）', scen='真实新录像自动关联', dev='真机', ev='livematch.json')
add('MATCH-03', req=['MATCH-03'], manual='接续 MATCH-02（-Suite LiveMatchRecheck）', scen='重启、重复同步、断开恢复', dev='真机', ev='livematch.json')
add('PERF-01', req=['PKG.install_dir','PERF-01.idle_ci'], manual='已建库首屏与 185 条冻结库口径（真机）', scen='安装占用与静置', dev=CI, ev='perf01-idle.json')
add('PERF-02', req=['PERF-02.ci'], manual='真机复测', scen='三轮压力', dev=CI, ev='perf02-memory.json + play01-diag.json')
add('PERF-03', req=['PERF-03.ci','PERF-03.exit_residue_ci','UI.exit_no_residue'], manual='真机复测与文件占用检查', scen='恢复与退出残留', dev=CI, ev='perf02-memory.json')

# ---------------- 第三轮（S1–S9）新增必过子项：追加到对应验收项
S1E=E('S1.offline_B_selected_delete','S1.changed_B_selected_delete','S1.first_offline','S1.all_offline','S1.slow_A_after_B','S1.keyboard_select','S1.undo_then_reselect','S1.switch_project_then_delete','S1.reconnect_then_delete','audit_offline_round2')
S2T=[L('drafts::tests::s2_later_then_edit_save_keeps_pending_draft'),L('drafts::tests::s2_stale_owner_cannot_clear_newer_draft'),L('drafts::tests::s2_two_pendings_corrupt_and_explicit_discard'),L('drafts::tests::s2_archive_failure_keeps_original')]+E('S2.later_keeps_pending_reenter')
S3T=['S3.stable_control','S3.swap_before_queue','S3.swap_before_read','S3.swap_during_encode','S3.rewrite_during_encode',L('identity::tests::s3_identity_offline_replaced_changing')]
S4T=[C('edit::s4_tests::s4_rescale_between_time_bases'),C('edit::s4_tests::s4_reconnect_is_one_undo_and_updates_locked')]
S5T=[L('legacy::tests::s5_file_swapped_between_preview_and_commit_is_stale')]
S6T=[C('edit::s6_s9_tests::s6_removed_or_replaced_media_is_not_a_dependency')]
S8T=[T('vmtest','bench::tests::every_injection_blocks_release'),T('vmtest','bench::tests::s8_metrics_are_structured')]
S9T=[C('edit::s6_s9_tests::s9_add_and_replace_is_one_undo_and_atomic')]+E('S9.replace_one_undo')
def more(i, extra):
    M[i]['required'] = M[i]['required'] + [x for x in extra if x not in M[i]['required']]
for i in ('VM-15','UI-02','VM-26'): more(i, S1E)
more('VM-25', S2T+S4T)
for i in ('VM-23','MED-06','DATA-03','VM-24'): more(i, S3T)
more('VM-19', S4T)
for i in ('VM-10','DATA-01'): more(i, S5T)
more('VM-23', S6T)
for i in ('PLAY-01','PERF-02','VM-33'): more(i, S8T)
for i in ('VM-26','UI-04'): more(i, S9T)
# 第四轮 T1～T5
T1T=[L('drafts::tests::t1_restore_same_id_dirty'),L('drafts::tests::t1_restart_pick_older_pending'),L('drafts::tests::t1_unreadable_session_preserved'),L('drafts::tests::t1_archive_failure_rollback')]+E('T1.restore_confirm_dirty')
T2T=['T2.legacy_retry_no_guards','T2.partial_multi_source_guards','T2.malformed_guards','T2.current_retry_control',L('identity::tests::t2_request_validation_variants')]
T3T=[L('reconnect::tests::t3_reconnect_unindexed_file'),L('reconnect::tests::t3_same_path_stale_library'),L('reconnect::tests::t3_reconnect_persist_undo')]+E('T3.null_id_fallback','T3.register_and_reconnect')
T5T=[T('vmtest','bench::tests::t5_units_are_separate')]
more('VM-25', T1T+T3T)
for i in ('VM-23','MED-06','VM-24'): more(i, T2T)
more('VM-19', T3T)
for i in ('PLAY-01','PERF-02','VM-33'): more(i, T5T)
more('VM-13', ['BENCH.query_1k'])
# 第五轮 U1～U5
U12=[L('workspace::tests::u1_restart_pick_older_directly_keeps_newer_session'),L('workspace::tests::u1_open_a_first_then_pick_b_and_restore_c_first'),
     L('workspace::tests::u1_unsaved_project_same_mtime_and_write_failure'),L('workspace::tests::u1_memory_edit_d_and_disk_c_both_kept'),
     L('workspace::tests::u2_archive_failure_blocks_every_write_path'),L('workspace::tests::u2_newer_version_and_writable_control')]+E('U2.read_only_blocks_writes','audit_independent_r4')
U3T=[L('identity::u3_tests::u3_six_source_groups')]+E('U3.unverified_blocks_export')
more('VM-25', U12)
for i in ('VM-19','VM-23'): more(i, U3T)
# 第六轮 V1～V5
V1T=[L("workspace::tests::v1_second_save_with_noncanonical_new_path"),L("workspace::tests::review5_different_id_at_saved_path_must_not_be_overwritten"),L('workspace::tests::review5_same_id_restored_draft_can_save'),
     L('workspace::tests::v1_restored_draft_never_overwrites_a_changed_target'),L('workspace::tests::v1_target_replaced_after_restore_and_same_name_save_as'),
     L('workspace::tests::v1_write_or_register_failure_restores_file_and_retry_succeeds'),L('workspace::tests::v1_concurrent_saves_only_one_wins'),
     'TEST.valmoments-studio.commands::tests::cmd_v1_restored_draft_does_not_overwrite_other_project']+E('V1.conflict_blocks_overwrite')
V23T=[L('reconnect::tests::review5_reconnect_register_failure_must_roll_back'),L('reconnect::tests::review5_reconnect_confirmation_must_not_authorize_another_file'),
      L('reconnect::tests::v2_every_failure_point_rolls_back_and_retry_is_clean'),L('reconnect::tests::v2_scan_replace_rolls_back_as_a_unit'),
      L('reconnect::tests::v3_confirmation_is_bound_to_one_candidate'),'TEST.valmoments-studio.commands::tests::cmd_v2_v3_reconnect_token_and_rollback']+E('V3.confirm_token_bound_to_candidate')
V4T=[T('vmtest','bench::tests::v4_legal_variants_still_pass'),T('vmtest','bench::tests::every_injection_blocks_release')]
BFT=[L('workspace::tests::review5_replace_undo_redo_save_reopen')]
more('VM-25', V1T)
for i in ('DATA-03','DATA-06'): more(i, V1T+V23T)
for i in ('VM-19','VM-23'): more(i, V23T)
for i in ('PERF-02','VM-33'): more(i, V4T)
more('VM-25', BFT)
assert len(M)==72, len(M)
import os
json.dump(M, open(os.path.join(os.path.dirname(os.path.abspath(__file__)), '..', 'ledger-map.json'), 'w', encoding='utf-8'), ensure_ascii=False, indent=1)
print(len(M))
