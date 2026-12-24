mod import;
mod openapi;
mod user;

use laravel::schedule::{self, Schedule};
use laravel::time::ToSpan;

#[schedule::tasks]
fn schedule(schedule: &mut Schedule) {
    // Each schedule is claimed under a row lock, so an overlapping run can't start one twice.
    schedule.call(crate::schedules::run_due).every_minute();
    schedule
        .call(crate::stats::record)
        .name("record-server-stats")
        .every_minute()
        .on_one_runner()
        .without_overlapping_for(5.minutes());
    schedule
        .call(crate::stats::prune)
        .name("prune-server-stats")
        .hourly()
        .on_one_runner();
    schedule
        .call(crate::models::ServerInvite::prune)
        .name("prune-invites")
        .hourly()
        .on_one_runner();
    schedule
        .call(crate::updates::check_all)
        .name("check-for-updates")
        .daily_at("06:00")
        .on_one_runner()
        .without_overlapping_for(2.hours());
}
