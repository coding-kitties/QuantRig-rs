use super::*;

#[test]
fn persisted_decisions_and_order_reasons_agree_across_modes() {
    let dir = tempfile::tempdir().unwrap();
    let settings = BacktestRunConfiguration {
        signal_storage_directory: Some(dir.path().into()),
        ..Default::default()
    };
    let decisions = MODES.map(|mode| {
        let (app, study) = cycle(mode);
        let run = app
            .run_backtest(&Cycle(50.), settings.for_study(&study))
            .unwrap();
        assert_eq!(run.signal_events.len(), 4);
        for (event, source) in run
            .signal_events
            .iter()
            .zip(["buy", "sell", "short", "cover"])
        {
            let fill = &run.fills[event.fill_index.unwrap()];
            assert_eq!(fill.source, source);
            assert_eq!(fill.decision_trace.as_ref().unwrap().card_name, source);
            assert_eq!(event.signal, fill.signal);
        }
        load_signals(dir.path(), run.run_id.as_ref().unwrap()).unwrap()
    });
    assert_eq!(decisions[0], decisions[1]);
}
