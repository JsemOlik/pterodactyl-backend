use app::jobs::RunScheduleTask;
use app::models::{
    ActivityLog, Allocation, Backup, Node, Schedule, Server, ServerStatus, Subuser, Task, TaskAction, User,
};
use app::permissions::Permission;
use laravel::db::Json;
use laravel::http::Method;
use laravel::http::client;
use laravel::model::{create, update};
use laravel::queue;
use laravel::testing::prelude::*;
use laravel::time::Timestamp;

struct Setup {
    owner: User,
    node: Node,
    server: Server,
}

async fn setup() -> laravel::Result<Setup> {
    let owner = User::factory().create().await?;
    let node = create!(Node::factory() { fqdn: "node.example.com", daemon_listen: 8080 }).await?;
    let allocation = create!(Allocation::factory() { node: &node }).await?;
    let server = create!(Server::factory() {
        node: &node,
        allocation: &allocation,
        owner: &owner,
        backup_limit: 2,
    })
    .await?;

    Ok(Setup { owner, node, server })
}

fn url(server: &Server, path: &str) -> String {
    format!("/api/v1/servers/{}/schedules{path}", server.uuid)
}

fn nightly() -> serde_json::Value {
    json!({
        "name": "Nightly restart",
        "cron": { "minute": "0", "hour": "4", "day_of_month": "*", "month": "*", "day_of_week": "*" },
    })
}

async fn events() -> laravel::Result<Vec<String>> {
    Ok(ActivityLog::query()
        .order_by(ActivityLog::id)
        .get()
        .await?
        .into_iter()
        .map(|log| log.event)
        .collect())
}

async fn task(schedule: &Schedule, sequence_id: i32, action: TaskAction, payload: &str) -> laravel::Result<Task> {
    create!(Task {
        schedule_id: schedule.id,
        sequence_id,
        action,
        payload,
    })
    .await
}

fn sent_to(http: &client::HttpFake, server: &Server) -> Vec<String> {
    let base = format!("https://node.example.com:8080/api/servers/{}", server.uuid);
    http.sent()
        .iter()
        .filter_map(|request| {
            let path = request.url().strip_prefix(&base)?;
            let body = request.json::<serde_json::Value>().unwrap_or_default();
            Some(match path {
                "/commands" => format!("command {}", body["commands"][0].as_str().unwrap_or_default()),
                "/power" => format!("power {}", body["action"].as_str().unwrap_or_default()),
                "/backup" => "backup".to_owned(),
                "" => "details".to_owned(),
                other => format!("{} {other}", request.method()),
            })
        })
        .collect()
}

#[laravel::test]
async fn schedules_are_created_changed_and_deleted(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;

    let created = app
        .post(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .json(nightly())
        .await
        .assert_status(201)
        .json();
    assert_eq!(created["is_active"], true);
    assert_eq!(created["cron"]["hour"], "4");
    let next: Timestamp = created["next_run_at"].as_str().unwrap().parse().unwrap();
    assert!(next > Timestamp::now() && next.strftime("%H:%M:%S").to_string() == "04:00:00");
    let id = created["id"].as_u64().unwrap();

    let mut bad = nightly();
    bad["cron"]["minute"] = json!("61");
    app.post(url(&setup.server, ""))
        .acting_as(&setup.owner)
        .json(bad)
        .await
        .assert_invalid(&["cron"]);

    let mut weekly = nightly();
    weekly["name"] = json!("Weekly");
    weekly["cron"]["day_of_week"] = json!("0");
    weekly["is_active"] = json!(false);
    let updated = app
        .patch(url(&setup.server, &format!("/{id}")))
        .acting_as(&setup.owner)
        .json(weekly)
        .await
        .assert_ok()
        .json();
    assert_eq!(updated["name"], "Weekly");
    assert_eq!(updated["is_active"], false);
    // Nothing is due while it's off.
    assert_eq!(updated["next_run_at"], serde_json::Value::Null);

    app.delete(url(&setup.server, &format!("/{id}")))
        .acting_as(&setup.owner)
        .await
        .assert_no_content();
    assert!(Schedule::find(id).await?.is_none());
    assert_eq!(
        events().await?,
        [
            "server:schedule.create",
            "server:schedule.update",
            "server:schedule.delete"
        ]
    );

    // Another server's schedule isn't reachable through this one.
    let other = create!(Schedule::factory() {}).await?;
    app.get(url(&setup.server, &format!("/{}", other.id)))
        .acting_as(&setup.owner)
        .await
        .assert_not_found();

    Ok(())
}

#[laravel::test]
async fn tasks_keep_their_order(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let schedule = create!(Schedule::factory() { server: &setup.server }).await?;
    let tasks = url(&setup.server, &format!("/{}/tasks", schedule.id));
    let payloads = |response: &serde_json::Value| -> Vec<String> {
        response["tasks"]
            .as_array()
            .unwrap()
            .iter()
            .map(|task| format!("{}:{}", task["sequence_id"], task["payload"].as_str().unwrap()))
            .collect()
    };

    for command in ["say one", "say two"] {
        app.post(&tasks)
            .acting_as(&setup.owner)
            .json(json!({ "action": "command", "payload": command, "time_offset": 0 }))
            .await
            .assert_status(201);
    }
    // Put in front: the others move down.
    let response = app
        .post(&tasks)
        .acting_as(&setup.owner)
        .json(json!({ "action": "power", "payload": "restart", "time_offset": 30, "sequence_id": 1 }))
        .await
        .assert_status(201)
        .json();
    assert_eq!(payloads(&response), ["1:restart", "2:say one", "3:say two"]);

    // Moved to the end: the ones after it move up.
    let restart = response["tasks"][0]["id"].as_u64().unwrap();
    let response = app
        .patch(format!("{tasks}/{restart}"))
        .acting_as(&setup.owner)
        .json(json!({ "action": "power", "payload": "restart", "time_offset": 30, "sequence_id": 9 }))
        .await
        .assert_ok()
        .json();
    assert_eq!(payloads(&response), ["1:say one", "2:say two", "3:restart"]);

    let first = response["tasks"][0]["id"].as_u64().unwrap();
    app.delete(format!("{tasks}/{first}"))
        .acting_as(&setup.owner)
        .await
        .assert_no_content();
    let response = app
        .get(url(&setup.server, &format!("/{}", schedule.id)))
        .acting_as(&setup.owner)
        .await
        .json();
    assert_eq!(payloads(&response), ["1:say two", "2:restart"]);

    // Payloads have to fit their action.
    app.post(&tasks)
        .acting_as(&setup.owner)
        .json(json!({ "action": "power", "payload": "explode", "time_offset": 0 }))
        .await
        .assert_invalid(&["payload"]);
    app.post(&tasks)
        .acting_as(&setup.owner)
        .json(json!({ "action": "command", "payload": " ", "time_offset": 0 }))
        .await
        .assert_invalid(&["payload"]);
    app.post(&tasks)
        .acting_as(&setup.owner)
        .json(json!({ "action": "command", "payload": "x", "time_offset": 901 }))
        .await
        .assert_invalid(&["time_offset"]);

    Ok(())
}

#[laravel::test]
async fn a_schedule_has_at_most_ten_tasks(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let schedule = create!(Schedule::factory() { server: &setup.server }).await?;
    for sequence_id in 1..=10 {
        task(&schedule, sequence_id, TaskAction::Command, "say hi").await?;
    }

    app.post(url(&setup.server, &format!("/{}/tasks", schedule.id)))
        .acting_as(&setup.owner)
        .json(json!({ "action": "command", "payload": "say one more", "time_offset": 0 }))
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn tasks_need_the_permission_for_what_they_do(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let helper = User::factory().create().await?;
    create!(Subuser {
        user_id: helper.id,
        server_id: setup.server.id,
        permissions: Json(vec![
            Permission::WebsocketConnect,
            Permission::ScheduleRead,
            Permission::ScheduleUpdate,
            Permission::ControlStart,
        ]),
    })
    .await?;
    let schedule = create!(Schedule::factory() { server: &setup.server }).await?;
    let tasks = url(&setup.server, &format!("/{}/tasks", schedule.id));

    app.post(&tasks)
        .acting_as(&helper)
        .json(json!({ "action": "power", "payload": "start", "time_offset": 0 }))
        .await
        .assert_status(201);
    for (action, payload) in [("power", "stop"), ("command", "op me"), ("backup", "")] {
        app.post(&tasks)
            .acting_as(&helper)
            .json(json!({ "action": action, "payload": payload, "time_offset": 0 }))
            .await
            .assert_status(403);
    }
    // Nor can they change a task that does something they can't.
    let console = task(&schedule, 2, TaskAction::Command, "op me").await?;
    app.patch(format!("{tasks}/{}", console.id))
        .acting_as(&helper)
        .json(json!({ "action": "power", "payload": "start", "time_offset": 0 }))
        .await
        .assert_status(403);

    Ok(())
}

#[laravel::test]
async fn running_a_schedule_does_its_tasks_in_order(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with("*", 204);
    // Off, but a manual run still goes.
    let schedule = create!(Schedule::factory() { server: &setup.server, is_active: false }).await?;
    task(&schedule, 2, TaskAction::Power, "restart").await?;
    task(&schedule, 1, TaskAction::Command, "say Restarting!").await?;

    app.post(url(&setup.server, &format!("/{}/run", schedule.id)))
        .acting_as(&setup.owner)
        .await
        .assert_status(202);

    assert_eq!(
        sent_to(&http, &setup.server),
        ["command say Restarting!", "power restart"]
    );
    let schedule = Schedule::find_or_fail(schedule.id).await?;
    assert!(!schedule.is_processing);
    assert!(schedule.last_run_at.is_some());
    assert!(
        Task::query()
            .filter(Task::schedule_id.eq(schedule.id) & Task::is_queued.eq(true))
            .count()
            .await?
            == 0
    );
    assert_eq!(events().await?, ["server:power.restart", "server:schedule.execute"]);

    // One without tasks has nothing to run.
    let empty = create!(Schedule::factory() { server: &setup.server }).await?;
    app.post(url(&setup.server, &format!("/{}/run", empty.id)))
        .acting_as(&setup.owner)
        .await
        .assert_status(409);

    Ok(())
}

#[laravel::test]
async fn a_failed_task_ends_the_run_unless_it_may_fail(_app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake()
        .with("*/commands", client::failed_connection())
        .with("*", 204);
    let schedule = create!(Schedule::factory() { server: &setup.server }).await?;
    let mut first = task(&schedule, 1, TaskAction::Command, "say hi").await?;
    task(&schedule, 2, TaskAction::Power, "restart").await?;

    app::schedules::run(schedule.id, true).await?;
    assert_eq!(sent_to(&http, &setup.server), ["command say hi"]);
    assert!(!Schedule::find_or_fail(schedule.id).await?.is_processing);

    update!(first {
        continue_on_failure: true
    })
    .await?;
    app::schedules::run(schedule.id, true).await?;
    assert_eq!(
        sent_to(&http, &setup.server),
        ["command say hi", "command say hi", "power restart"]
    );

    Ok(())
}

#[laravel::test]
async fn due_schedules_run_and_move_on(_app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with("*", 204);
    let earlier = Timestamp::now() - 1.minutes();
    let due = create!(Schedule::factory() { server: &setup.server, next_run_at: Some(earlier) }).await?;
    task(&due, 1, TaskAction::Command, "say due").await?;
    let off = create!(Schedule::factory() {
        server: &setup.server,
        is_active: false,
        next_run_at: Some(earlier),
    })
    .await?;
    task(&off, 1, TaskAction::Command, "say off").await?;
    let later = create!(Schedule::factory() {
        server: &setup.server,
        next_run_at: Some(Timestamp::now() + 1.hours()),
    })
    .await?;
    task(&later, 1, TaskAction::Command, "say later").await?;
    let restoring =
        create!(Server::factory() { node: &setup.node, status: Some(ServerStatus::RestoringBackup) }).await?;
    let busy = create!(Schedule::factory() { server: &restoring, next_run_at: Some(earlier) }).await?;
    task(&busy, 1, TaskAction::Command, "say busy").await?;

    app::schedules::run_due().await?;

    assert_eq!(sent_to(&http, &setup.server), ["command say due"]);
    assert!(sent_to(&http, &restoring).is_empty());
    let due = Schedule::find_or_fail(due.id).await?;
    // 04:00 UTC next.
    assert!(due.next_run_at.unwrap() > Timestamp::now());
    assert_eq!(due.next_run_at.unwrap().strftime("%H:%M").to_string(), "04:00");
    // Runs on the timetable aren't someone's doing, so they aren't in the feed.
    assert!(events().await?.is_empty());

    Ok(())
}

#[laravel::test]
async fn tasks_wait_their_offset(_app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let queue = queue::fake();
    let schedule = create!(Schedule::factory() {
        server: &setup.server,
        next_run_at: Some(Timestamp::now() - 1.minutes()),
    })
    .await?;
    let first = create!(Task {
        schedule_id: schedule.id,
        sequence_id: 1,
        action: TaskAction::Command,
        payload: "say hi",
        time_offset: 45,
    })
    .await?;

    app::schedules::run_due().await?;
    queue.assert_pushed_where::<RunScheduleTask>(|job| {
        job.task_id == first.id && !job.manual && job.delay() == 45.seconds()
    });
    assert!(Schedule::find_or_fail(schedule.id).await?.is_processing);
    assert!(Task::find_or_fail(first.id).await?.is_queued);

    // A run under way isn't started again.
    assert!(app::schedules::run(schedule.id, true).await.is_err());

    Ok(())
}

#[laravel::test]
async fn online_only_schedules_skip_runs_while_the_server_is_off(_app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with(
        "*/api/servers/*",
        client::response().json(json!({ "state": "offline", "is_suspended": false, "utilization": {} })),
    );
    let schedule = create!(Schedule::factory() { server: &setup.server, only_when_online: true }).await?;
    task(&schedule, 1, TaskAction::Command, "say hi").await?;

    app::schedules::run(schedule.id, true).await?;

    assert_eq!(sent_to(&http, &setup.server), ["details"]);
    let schedule = Schedule::find_or_fail(schedule.id).await?;
    assert!(!schedule.is_processing && schedule.last_run_at.is_some());

    Ok(())
}

#[laravel::test]
async fn scheduled_backups_make_room_by_deleting_the_oldest_unlocked_one(_app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let http = client::fake().with("*", 204);
    let locked = create!(Backup::factory() {
        server: &setup.server,
        is_locked: true,
        created_at: Timestamp::now() - 72.hours(),
    })
    .await?;
    let oldest =
        create!(Backup::factory() { server: &setup.server, created_at: Timestamp::now() - 48.hours() }).await?;
    let schedule = create!(Schedule::factory() { server: &setup.server }).await?;
    task(&schedule, 1, TaskAction::Backup, "logs/\n*.tmp").await?;

    // The server is at its limit of 2.
    app::schedules::run(schedule.id, true).await?;

    let started = http
        .sent()
        .into_iter()
        .find(|request| request.url().ends_with("/backup"))
        .unwrap();
    assert_eq!(started.json::<serde_json::Value>().unwrap()["ignore"], "logs/\n*.tmp");
    http.assert_sent(|request| {
        request.method() == Method::DELETE && request.url().ends_with(&format!("/backup/{}", oldest.uuid))
    });
    assert!(Backup::find(oldest.id).await?.is_none());
    assert!(Backup::find(locked.id).await?.is_some());
    assert_eq!(
        Backup::query()
            .filter(Backup::server_id.eq(setup.server.id))
            .count()
            .await?,
        2
    );
    assert_eq!(events().await?, ["server:backup.start", "server:backup.delete"]);

    // With only locked backups left to delete, there's no room.
    update!(Backup::query().filter(Backup::server_id.eq(setup.server.id)) { is_locked: true }).await?;
    app::schedules::run(schedule.id, true).await?;
    assert_eq!(
        Backup::query()
            .filter(Backup::server_id.eq(setup.server.id))
            .count()
            .await?,
        2
    );

    Ok(())
}

/// Wings reporting that the server's newest backup is finished.
async fn finish_newest(app: &Application, setup: &Setup, successful: bool) -> laravel::Result<Backup> {
    let newest = Backup::query()
        .filter(Backup::server_id.eq(setup.server.id))
        .order_by(Backup::id.desc())
        .first_or_fail()
        .await?;
    app.post(format!("/api/remote/backups/{}", newest.uuid))
        .token(format!(
            "{}.{}",
            setup.node.daemon_token_id,
            setup.node.daemon_token.as_str()
        ))
        .json(json!({ "successful": successful, "checksum": "abc", "checksum_type": "sha1", "size": 1 }))
        .await
        .assert_no_content();

    Ok(newest)
}

#[laravel::test]
async fn a_backup_task_keeps_as_many_of_its_own_as_it_should(app: Application) -> laravel::Result<()> {
    let mut setup = setup().await?;
    update!(setup.server { backup_limit: 10 }).await?;
    let _http = client::fake().with("*", 204);
    let by_hand =
        create!(Backup::factory() { server: &setup.server, created_at: Timestamp::now() - 48.hours() }).await?;
    let schedule = create!(Schedule::factory() { server: &setup.server }).await?;
    let backup = task(&schedule, 1, TaskAction::Backup, "").await?;
    Task::query()
        .filter(Task::id.eq(backup.id))
        .update()
        .keep(Some(2))
        .await?;
    let made_by_hand_or = async |ids: &[u64]| -> laravel::Result<bool> {
        let mut left = Backup::query().order_by(Backup::id).pluck(Backup::id).await?;
        left.retain(|id| *id != by_hand.id);
        Ok(left == ids && Backup::find(by_hand.id).await?.is_some())
    };

    // The throttle is for people, but counts these too.
    let mut made = Vec::new();
    for hour in 0..4 {
        app.travel_to(Timestamp::now() + (hour * 6).hours());
        app::schedules::run(schedule.id, true).await?;
        made.push(finish_newest(&app, &setup, true).await?.id);
    }
    assert!(made_by_hand_or(&made[2..]).await?);

    // A failed one costs nothing.
    app.travel_to(Timestamp::now() + 30.hours());
    app::schedules::run(schedule.id, true).await?;
    let failed = finish_newest(&app, &setup, false).await?.id;
    assert!(made_by_hand_or(&[made[2], made[3], failed]).await?);

    // Locked ones stay on top of the two.
    Backup::query()
        .filter(Backup::id.eq(made[2]))
        .update()
        .is_locked(true)
        .await?;
    app.travel_to(Timestamp::now() + 36.hours());
    app::schedules::run(schedule.id, true).await?;
    let newest = finish_newest(&app, &setup, true).await?.id;
    assert!(made_by_hand_or(&[made[2], made[3], failed, newest]).await?);

    Ok(())
}

#[laravel::test]
async fn a_task_that_keeps_backups_gives_up_its_own_first(_app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let _http = client::fake().with("*", 204);
    let schedule = create!(Schedule::factory() { server: &setup.server }).await?;
    let backup = task(&schedule, 1, TaskAction::Backup, "").await?;
    Task::query()
        .filter(Task::id.eq(backup.id))
        .update()
        .keep(Some(2))
        .await?;
    let by_hand =
        create!(Backup::factory() { server: &setup.server, created_at: Timestamp::now() - 48.hours() }).await?;
    let own = create!(Backup::factory() {
        server: &setup.server,
        task_id: Some(backup.id),
        created_at: Timestamp::now() - 24.hours(),
    })
    .await?;

    // At the limit of 2, with the older one made by hand.
    app::schedules::run(schedule.id, true).await?;

    assert!(Backup::find(own.id).await?.is_none());
    assert!(Backup::find(by_hand.id).await?.is_some());

    Ok(())
}

#[laravel::test]
async fn a_task_cant_keep_more_backups_than_the_server_can_have(app: Application) -> laravel::Result<()> {
    let setup = setup().await?;
    let schedule = create!(Schedule::factory() { server: &setup.server }).await?;
    let add = async |body: serde_json::Value| {
        app.post(url(&setup.server, &format!("/{}/tasks", schedule.id)))
            .acting_as(&setup.owner)
            .json(body)
            .await
    };

    for keep in [0, 3] {
        let refused = add(json!({ "action": "backup", "time_offset": 0, "keep": keep })).await;
        assert_eq!(refused.status(), 422);
        assert!(refused.json()["errors"]["keep"][0].is_string());
    }
    let added = add(json!({ "action": "backup", "time_offset": 0, "keep": 2 })).await;
    assert_eq!(added.assert_status(201).json()["tasks"][0]["keep"], 2);
    // It means nothing for other tasks.
    let added = add(json!({ "action": "command", "payload": "say hi", "time_offset": 0, "keep": 2 })).await;
    assert_eq!(added.assert_status(201).json()["tasks"][1]["keep"], json!(null));

    Ok(())
}
