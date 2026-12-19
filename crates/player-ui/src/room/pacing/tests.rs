use super::*;

#[test]
fn preview18_gate_and_backlog_keep_the_normal_deadline() {
    let origin = Instant::now();
    let us = Duration::from_micros;
    // 第 109 帧。上次直提刚结束，普通复查要等约 17 ms，已超过迟到边界。
    let wake = origin + us(4_642_289);
    let mut plan = Plan::new(wake, us(16_000), Some(us(33_000)));
    let normal = plan.initial(wake, false, false);
    let (check, why) = plan.initial(wake, true, true);
    assert_eq!(why, Wake::WindowGate);
    assert_eq!(check, wake + us(3_000));
    assert!(1_802_614 + (check - wake).as_micros() < 1_816_000);
    assert_eq!(plan.after(check, why, true), Some(normal));
    assert_eq!(plan.after(check, why, false), Some(normal));
    assert_eq!(plan.initial(normal.0 - us(4_000), true, false), normal);

    // 第 114 帧。前一次 GPUI 采样时媒体时钟 1,883,536 us，114 已经到期。
    // 存在积压时应在旧 direct (1,899,470 us) 和下一次 GPUI 检查之前留一次机会。
    let wake = origin + us(4_723_194);
    let mut plan = Plan::new(wake, us(16_000), Some(us(31_800)));
    let (check, why) = plan.initial(wake, false, true);
    let projected = 1_883_536 + (check - wake).as_micros();
    assert_eq!(why, Wake::Backlog);
    assert!((1_883_000..1_899_000).contains(&projected));
    assert!(check < origin + us(4_739_126));
    assert_eq!(
        plan.after(check, why, true),
        Some((plan.first, Wake::Scheduled))
    );
    assert!(plan.backlog_check(check, why).is_none());
    let when = plan.first;
    let (extra, kind) = plan.backlog_check(when, Wake::Scheduled).unwrap();
    assert_eq!(kind, Wake::Backlog);
    assert_eq!(plan.after(extra, kind, false).unwrap().1, Wake::Recovery);
}

#[test]
fn extra_wakes_do_not_rearm_stale_deadlines() {
    let start = Instant::now();
    let ms = Duration::from_millis;
    let mut plan = Plan::new(start, ms(16), Some(ms(32)));
    assert_eq!(plan.backlog_check(start + ms(30), Wake::Scheduled), None);
    assert_eq!(
        plan.after(start + ms(18), Wake::WindowGate, true),
        Some((start + ms(36), Wake::Recovery))
    );
    assert_eq!(plan.after(start + MAX_GAP, Wake::Backlog, true), None);
    let split = Plan::new(start, ms(12), Some(ms(32)));
    assert!(split.backlog_check(split.first, Wake::Scheduled).is_none());
    let initial = Plan::new(start, ms(16), None);
    assert!(
        initial
            .backlog_check(initial.first, Wake::Scheduled)
            .is_none()
    );
}

#[test]
fn resume_frame_124_has_one_opportunity_before_the_next_slow_refresh() {
    // Preview 16 记录。前一次 direct 完成后，距下一次 GPUI 检查仍有 15.198 ms。
    let base = Instant::now();
    let us = Duration::from_micros;
    let mut plan = Plan::new(base + us(3_119_938), us(16_000), Some(us(31_271)));
    let direct_end = base + us(3_136_011);
    let wake = base + us(3_151_209);
    let mut normal = Plan::new(base + us(3_119_938), us(16_000), Some(us(31_271)));
    let next = normal.after(direct_end, Wake::Scheduled, false);
    assert!(next.unwrap().0 > wake);
    let mut until = Some(base + us(3_200_000));
    assert_eq!(
        plan.resume_check(direct_end, Wake::Scheduled, &mut until, || Ok(false))
            .unwrap(),
        None
    );
    let (check, why) = plan
        .resume_check(direct_end, Wake::Scheduled, &mut until, || Ok(true))
        .unwrap()
        .unwrap();
    assert_eq!(why, Wake::Resume);
    assert!(check > direct_end && check < wake);
    let projected = 2_053_827 + (check - (base + us(3_135_727))).as_micros();
    assert!((2_050_000..=2_066_000).contains(&projected));
    let observed = 2_069_305;
    assert!(observed >= 2_067_000 && projected < observed);
    assert_eq!(plan.after(check, why, true), next);
    assert_eq!(
        plan.resume_check(check, Wake::Scheduled, &mut until, || unreachable!())
            .unwrap(),
        None
    );
}

#[test]
fn resume_check_respects_nearby_deadlines_reset_and_startup_expiration() {
    let start = Instant::now();
    let ms = Duration::from_millis;
    let plan = Plan::new(start, ms(15), None);
    let mut p = Pacing {
        resume_until: Some(start + ms(20)),
        ..Default::default()
    };
    for (at, wake) in [
        (10, Wake::Resume),
        (10, Wake::GateRetry),
        (10, Wake::Recovery),
        (14, Wake::Scheduled),
        (20, Wake::Scheduled),
    ] {
        assert_eq!(
            plan.resume_check(start + ms(at), wake, &mut p.resume_until, || unreachable!())
                .unwrap(),
            None
        );
    }
    p.deadlines(start + ms(20), ms(15));
    assert!(p.resume_until.is_none());
    p.resume_until = Some(start + ms(200));
    p.reset();
    assert!(p.resume_until.is_none());
}
#[test]
fn prime_then_only_arm_on_sustained_slow_callbacks() {
    let mut p = Pacing::default();
    let start = Instant::now();
    let source = Duration::from_micros(16667);
    let mut check = |ms| {
        p.deadlines(start + Duration::from_millis(ms), source)
            .map(|plan| plan.first.duration_since(start).as_millis())
    };
    assert_eq!(check(0), Some(11));
    assert_eq!(check(16), Some(27));
    assert_eq!(check(48), None);
    assert_eq!(check(65), None);
    assert_eq!(check(97), None);
    assert_eq!(check(129), Some(145));
    assert_eq!(check(258), None);
    assert_eq!(check(290), None);
    assert_eq!(check(322), Some(338));
    p.reset();
    assert_eq!(
        p.deadlines(start, source),
        Some(Plan::new(start, source, None))
    );
    p.disabled = true;
    assert_eq!(p.deadlines(start, source), None);
}
#[test]
fn bounded_extra_check_for_shorter_pts_bursts() {
    let mut p = Pacing::default();
    let start = Instant::now();
    let mut step = |ms, frame| {
        p.deadlines(
            start + Duration::from_millis(ms),
            Duration::from_millis(frame),
        )
        .map(|Plan { first, second, .. }| {
            (
                (first - start).as_millis(),
                second.map(|t| (t - start).as_millis()),
            )
        })
    };
    step(0, 16);
    step(32, 16);
    assert_eq!(step(64, 16), Some((80, None)));
    assert_eq!(step(96, 14), Some((106, Some(117))));
    assert_eq!(step(128, 16), Some((144, None)));
    assert_eq!(step(144, 14), None);
}

#[test]
fn a_missed_callback_has_a_bounded_recovery_without_catch_up() {
    let start = Instant::now();
    let ms = Duration::from_millis;
    let mut plan = Plan::new(start, ms(14), Some(ms(30)));
    assert_eq!(plan.next(start + ms(10)), Some((start + ms(20), false)));
    assert_eq!(
        plan.next(start + ms(20)),
        Some((start + Duration::from_micros(33_500), true))
    );
    assert_eq!(
        plan.next(start + ms(52)),
        Some((start + Duration::from_micros(53_500), true))
    );
    assert!(plan.next(start + ms(54)).is_none());
    let mut plan = Plan::new(start, ms(14), Some(ms(34)));
    assert!(plan.next(start + MAX_GAP).is_none());
}

#[test]
fn gate_retry_is_bounded_and_preserves_other_deadlines() {
    let now = Instant::now();
    let ms = Duration::from_millis;
    let mut plan = Plan::new(now, ms(14), Some(ms(30)));
    let retry = now + Duration::from_micros(11500);
    assert_eq!(
        plan.after(now + ms(10), Wake::Scheduled, true),
        Some((retry, Wake::GateRetry))
    );
    assert_eq!(
        plan.after(retry, Wake::GateRetry, true),
        Some((now + ms(20), Wake::Scheduled))
    );
    assert_eq!(
        plan.after(now + ms(20), Wake::Scheduled, false),
        Some((now + Duration::from_micros(33500), Wake::Recovery))
    );
    assert_eq!(
        plan.after(now + ms(34), Wake::Recovery, true),
        Some((now + Duration::from_micros(43500), Wake::Recovery))
    );
}

#[test]
fn final_gate_recheck_requires_slack_and_does_not_recurse() {
    let ms = Duration::from_millis;
    let now = Instant::now();
    let mut plan = Plan::new(now, ms(16), Some(ms(32)));
    assert_eq!(
        plan.after(now + ms(18), Wake::GateRetry, true),
        Some((now + ms(21), Wake::GateFinal))
    );
    assert_eq!(
        plan.after(now + ms(21), Wake::GateFinal, true),
        Some((now + ms(36), Wake::Recovery))
    );
    let mut tight = Plan::new(now, ms(16), Some(ms(32)));
    assert_eq!(
        tight.after(now + ms(28), Wake::GateRetry, true),
        Some((now + ms(36), Wake::Recovery))
    );
    let mut priming = Plan::new(now, ms(16), None);
    assert_eq!(priming.after(now + ms(23), Wake::GateRetry, true), None);
}

#[test]
fn gate_retry_does_not_crowd_next_wake_or_extend_a_stale_plan() {
    let now = Instant::now();
    let ms = Duration::from_millis;
    let mut plan = Plan::new(now, ms(14), Some(ms(30)));
    assert_eq!(
        plan.after(now + ms(18), Wake::Scheduled, true),
        Some((now + ms(20), Wake::Scheduled))
    );
    assert_eq!(plan.after(now + MAX_GAP, Wake::Scheduled, true), None);
}

#[test]
fn low_rate_source_does_not_arm_a_second_wake() {
    let start = Instant::now();
    let mut p = Pacing::default();
    for i in 0..40 {
        assert_eq!(
            p.deadlines(
                start + Duration::from_millis(i * 32),
                Duration::from_millis(33)
            ),
            None
        );
    }
}
