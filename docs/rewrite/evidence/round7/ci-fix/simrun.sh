P=<P>; F=$P/ValMoments/desktop/src-tauri/src/commands_tests_c.rs
cd <work>
for k in pre post; do cp sim-$k.rs $F; VM_SIM_WIN_PIN=1 bash cmdtest.sh sim-win-pin-$k 'tests_c::cmd_c_export_exceptions'; done
cp commands_tests_c.loop2.rs $F; echo restored > logs/sim.done
