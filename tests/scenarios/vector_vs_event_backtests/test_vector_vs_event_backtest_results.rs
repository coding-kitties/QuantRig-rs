use super::*;

#[test]
fn cycle_matches_next_open_fills_and_all_state_backends() {
    let (vector, study) = cycle(BacktestMode::Vector);
    let (event, _) = cycle(BacktestMode::EventDriven);
    let reference = vector.run_backtest(&Cycle(50.0), &study).unwrap();
    assert_eq!(
        reference.fills.iter().map(|f| f.price).collect::<Vec<_>>(),
        [110., 90., 120., 90.]
    );
    assert!((reference.final_equity - (100. - 50. * 20. / 110. + 50. * 30. / 120.)).abs() < 1e-9);
    for event_state_backend in [
        EventStateBackend::Rust,
        EventStateBackend::Memory,
        EventStateBackend::Sql,
    ] {
        let options = BacktestRunConfiguration {
            event_state_backend,
            ..Default::default()
        };
        let result = event
            .run_backtest(&Cycle(50.0), options.for_study(&study))
            .unwrap();
        assert_eq!(result.fills, reference.fills);
        assert_eq!(result.final_equity, reference.final_equity);
    }
    let options = BacktestRunConfiguration {
        dynamic_position_sizing: true,
        ..Default::default()
    };
    let dynamic = event
        .run_backtest(&Cycle(50.0), options.for_study(&study))
        .unwrap();
    assert!((dynamic.fills[2].quantity - (100. - 50. * 20. / 110.) / 240.).abs() < 1e-9);
}

#[test]
fn recycled_workers_preserve_order_and_isolate_invalid_strategies() {
    for mode in [BacktestMode::Vector, BacktestMode::EventDriven] {
        let (app, study) = cycle(mode);
        let mut options = BacktestRunConfiguration {
            n_workers: Some(2),
            max_tasks_per_child: Some(1),
            ..Default::default()
        };
        let runs = app
            .run_backtests_parallel(
                &[&Cycle(25.), &Cycle(0.), &Cycle(50.)],
                options.for_study(&study),
            )
            .unwrap();
        assert!(runs[1].is_err());
        for (i, size) in [(0, 25.), (2, 50.)] {
            assert_eq!(
                runs[i].as_ref().unwrap().fills,
                app.run_backtest(&Cycle(size), &study).unwrap().fills
            );
        }
        options.continue_on_error = false;
        assert!(
            app.run_backtests_parallel(&[&Cycle(0.), &Cycle(50.)], options.for_study(&study))
                .is_err()
        );
    }
}
