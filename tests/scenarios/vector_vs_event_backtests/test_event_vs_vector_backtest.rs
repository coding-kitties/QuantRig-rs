use super::*;

#[test]
fn long_and_short_reversals_settle_the_exit_before_the_new_entry() {
    for mode in MODES {
        for (entry, exit, reverse) in [
            (
                SignalSide::OpenLong,
                SignalSide::CloseLong,
                SignalSide::OpenShort,
            ),
            (
                SignalSide::OpenShort,
                SignalSide::CloseShort,
                SignalSide::OpenLong,
            ),
        ] {
            let (app, study) = synthetic(
                mode,
                &[(100., 100.), (100., 105.), (105., 110.), (110., 115.)],
            );
            let strategy = Scenario::new(&[(entry, 100.), (reverse, 110.), (exit, 110.)]);
            let result = app.run_backtest(&strategy, &study).unwrap();
            assert_eq!(result.fills.len(), 3);
            assert_eq!(result.fills[1].timestamp, result.fills[2].timestamp);
            assert_eq!(result.fills[1].source, format!("{exit:?}"));
            assert_eq!(result.fills[2].source, format!("{reverse:?}"));
        }
    }
}
