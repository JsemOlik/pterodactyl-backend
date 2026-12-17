mod import;
mod openapi;
mod user;

use laravel::schedule::{self, Schedule};

#[schedule::tasks]
fn schedule(schedule: &mut Schedule) {
    // Each schedule is claimed under a row lock, so an overlapping run can't start one twice.
    schedule.call(crate::schedules::run_due).every_minute();
}
