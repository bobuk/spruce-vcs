import type { Cm, DeployRow, LiveDeploy, ProjectDeploys, RepositoryDeploys } from "cm:types/api";
import { ok, same } from "cm:lib/check";
import { asks, at, has, holds, labels, words } from "cm:lib/panel_tree";
import { chip, detail, duration, panel, view } from "./deploys";

/** Выкладка, что началась в `1000 * id` и шла `took` секунд. */
const deploy = (id: number, state: string, took?: number, more: Partial<DeployRow> = {}): DeployRow => ({
  id, state, commit: "b86981fb60007f8ffaaba2797c362f6a86349f7b", created_at: 1000 * id, tickets: 1, reason: "", version: "",
  ...(state === "waiting" ? {} : { started_at: 1000 * id }), ...(took === undefined ? {} : { ended_at: 1000 * id + took }), ...more,
});
const live = (more: Partial<LiveDeploy> = {}): LiveDeploy => ({ last_passed: "", held: false, fails_in_row: 0, ...more });
const tickets = (n: number) => Array.from({ length: n }, (_, i) => ({ ticket: `r${i + 1}#01`, title: `Ticket ${i + 1}` }));
const USUAL = [
  deploy(178, "passed", 2108), deploy(142, "passed", 489, { tickets: 4 }),
  deploy(141, "nothing_to_release", 5, { version: "v0.5.0" }), deploy(132, "passed", 473, { tickets: 7 }),
];
/** Репозиторий; главный в Проекте тот, чей id 10. */
const repo = (more: Partial<RepositoryDeploys> = {}, id = 10, name = "spruce-vcs", command = true): RepositoryDeploys => ({
  repository: { id, name, main: id === 10, base_branch: "main", deploy_command: command, run_command: false },
  listed: true, deploys_whole: true, undeployed_whole: true, deploy: live(), deploys: USUAL, undeployed: [], ...more,
});
const known = (repositories: RepositoryDeploys[], more: Partial<ProjectDeploys> = {}): ProjectDeploys => ({ alone: false, left_out: 0, missing: [], repositories, ...more });
const cm = (...repositories: RepositoryDeploys[]): Cm<"deploys"> => ({ now: 200_000, lang: "ru", deploys: { state: "ready", data: known(repositories) } });
const lacks = (tree: JSX.Child, part: string): void => ok(!words(tree).includes(part), `«${part}» is in: ${words(tree)}`);

export function test_durations_read_as_minutes_and_seconds(): void {
  same([0, 5, 61, 480, 2108, 3600, 3700].map(duration), ["0 с", "5 с", "1 мин 1 с", "8 мин", "35 мин 8 с", "1 ч", "1 ч 1 мин"]);
}

export function test_a_slow_deploy_is_more_than_twice_the_median_of_the_others(): void {
  const slow = (took: number, others: DeployRow[], state = "passed"): boolean => {
    const d = deploy(9, state, took);
    return detail(d, [d, ...others]).includes("долго");
  };
  const two = [deploy(1, "passed", 100), deploy(2, "passed", 200)];
  same([slow(300, two), slow(301, two)], [false, true], "twice the median of an even list");
  // Неудачные и те, чьё время неизвестно, в медиану не входят; сама выкладка тоже.
  const noise = [deploy(3, "rolled_back", 1), deploy(4, "passed"), deploy(5, "running")];
  same([slow(200, [deploy(1, "passed", 100), ...noise]), slow(201, [deploy(1, "passed", 100), ...noise])], [false, true], "an odd list with noise");
  same([slow(9999, noise), slow(9999, [deploy(1, "passed", 0)]), slow(9999, two, "rolled_back")], [false, false, false], "nothing to compare with");
  holds(detail(deploy(178, "passed", 2108), USUAL), "шла 35 мин 8 с — долго, обычно 8 мин 1 с");
}

export function test_the_detail_of_a_deploy(): void {
  const says = (d: DeployRow): string => detail(d, [d]);
  same(says(deploy(1, "passed", 489, { tickets: 4 })), "b86981fb, Тикетов: 4, шла 8 мин 9 с");
  same(says(deploy(1, "passed", -5)), "b86981fb, Тикетов: 1, шла 0 с", "an end before the start");
  same(says(deploy(1, "passed")), "b86981fb, Тикетов: 1", "no known duration");
  same(says(deploy(1, "waiting")), "b86981fb, Тикетов: 1, ещё не началась");
  same(says(deploy(1, "running")), "b86981fb, Тикетов: 1, идёт сейчас");
  same(says(deploy(1, "nothing_to_release", 5, { version: "v0.5.0" })), "b86981fb, Тикетов: 1, v0.5.0 уже вышла");
  same(says(deploy(1, "nothing_to_release", 5)), "b86981fb, Тикетов: 1, эта версия уже вышла");
  // Ожидание начала видно с 60 секунд.
  same(says(deploy(7, "running", undefined, { created_at: 7000 - 59 })), "b86981fb, Тикетов: 1, идёт сейчас");
  same(says(deploy(7, "running", undefined, { created_at: 7000 - 60 })), "b86981fb, Тикетов: 1, идёт сейчас, ждала начала 1 мин");
}

export function test_every_state_has_its_words(): void {
  const all = {
    waiting: "○ | ждёт", running: "○ | идёт", passed: "✓ | выложена", rolled_back: "✗ | откачена", held: "✗ | остановлена",
    cancelled: "○ | отменена", nothing_to_release: "✓ | нечего выкладывать", rollback_failed: "✗ | упала, откат не удался",
    no_rollback: "✗ | упала, откатывать не на что", unknown: "○ | результат неизвестен", something_new: "○ | something_new",
  };
  for (const [state, want] of Object.entries(all)) {
    const row = words(at(view(cm(repo({ deploys: [deploy(3, state)] }))), "deploy-3"));
    ok(row.startsWith("#3 | ") && row.endsWith(` | ${want}`), `${state}: ${row}`);
  }
}

export function test_the_last_five_deploys_are_rows(): void {
  const tree = view(cm(repo({ deploys: [9, 8, 7, 6, 5, 4].map((id) => deploy(id, "passed", 60)) })));
  same(at(tree, "deploys").children.map((c) => words(c).split(" | ")[0]), ["#9", "#8", "#7", "#6", "#5"]);
  same(words(at(tree, "deploy-9")), "#9 | b86981fb, Тикетов: 1, шла 1 мин | ✓ | выложена");
}

export function test_held_goes_before_failures_and_failures_before_the_last_deploy(): void {
  const running = { deploys: [deploy(5, "running")] };
  const cases: [RepositoryDeploys, string, string][] = [
    [repo({ ...running, deploy: live({ held: true, fails_in_row: 2 }) }), "**Выкладки остановлены** (held)", "✗ | spruce-vcs: остановлены"],
    [repo({ ...running, deploy: live({ fails_in_row: 3 }) }), "**Выкладки падают:** 3 неудачных подряд.", "✗ | spruce-vcs: падают (3 подряд)"],
    [repo(running), "Выкладки в порядке; #5 идёт.", "○ | spruce-vcs: #5 идёт"],
    [repo(), "Выкладки в порядке.", "✓ | spruce-vcs: #178 выложена"],
    [repo({ deploys: [] }), "Выкладки в порядке.", "○ | spruce-vcs: выкладок не было"],
  ];
  for (const [e, long, brief] of cases) {
    // Имя Репозитория в заголовке, состояние сразу под ним; название панели рисует CM.
    holds(words(view(cm(e))), `spruce-vcs | ${long}`);
    same(words(chip(cm({ ...e, undeployed: tickets(3) }))), `${brief} | ждут выкладки: 3`);
  }
  same(labels(chip(cm(repo()))), "", "the presses of the chip");
}

export function test_nothing_deployed_and_nothing_waits(): void {
  const tree = view(cm(repo({ deploys: [] })));
  holds(words(tree), "Выкладок ещё не было.");
  holds(words(tree), "Все Тикеты в main выложены.");
  same([has(tree, "deploys"), has(tree, "undeployed"), has(tree, "repositories")], [false, false, false]);
}

export function test_at_most_ten_waiting_tickets_are_named(): void {
  const tree = view(cm(repo({ undeployed: tickets(13) })));
  holds(words(tree), "**13** Тикетов в main ждут выкладки:");
  same(at(tree, "undeployed").children.length, 10);
  same(words(at(tree, "ticket-r10#01")), "r10#01: Ticket 10");
  holds(words(tree), "…и ещё 3");
  lacks(view(cm(repo({ undeployed: tickets(10) }))), "и ещё");
}

export function test_other_repositories_get_a_row_each(): void {
  const tree = view(cm(
    repo(), repo({ deploy: live({ held: true, fails_in_row: 4 }), deploys: [deploy(9, "held", 3)], undeployed: tickets(2) }, 11, "site"),
    repo({ deploy: live({ fails_in_row: 2 }), deploys: [] }, 12, "docs"),
  ));
  same(at(tree, "repositories").children.map((c) => words(c)), [
    "site | #9 остановлена, ждут выкладки: 2 | ✗ | остановлены",
    "docs | выкладок не было, ждут выкладки: 0 | ✗ | падают (2 подряд)",
  ]);
}

export function test_the_button_proposes_one_deploy_of_this_repository(): void {
  const tree = view(cm(repo(), repo({}, 11, "site")));
  same(labels(tree), "Выложить", "the only press");
  // Без `repo` это Репозиторий самой панели. На `deploy` CM всегда спрашивает «Точно?»;
  // своего вопроса и второй кнопки «да» панель не даёт.
  same(asks(tree, "ship"), { kind: "deploy" });
  same(at(tree, "ship").props["confirm"], undefined, "a question of the panel's own");
  same(panel.actions, ["deploy"]);
  // Без подтверждённой команды кнопки нет, и команда другого Репозитория её не даёт.
  same(labels(view(cm(repo({}, 10, "spruce-vcs", false), repo({}, 11, "site")))), "");
}

export function test_what_could_not_be_read_is_unknown_and_not_empty(): void {
  for (const state of ["failed", "missing"] as const) {
    const given: Cm<"deploys"> = { now: 1, lang: "ru", deploys: { state, reason: "timeout" } };
    same(words(view(given)), "Выкладки неизвестны | Данных нет: CM не успел их прочитать.");
    same(words(chip(given)), "○ | Выкладки | нет данных");
  }
  const { deploy: _d, deploys: _l, undeployed: _u, ...bare } = repo({ deploys_whole: false, undeployed_whole: false });
  const tree = view(cm(bare));
  for (const part of ["остановлены ли выкладки, неизвестно", "Выкладки неизвестны", "Ждут ли Тикеты выкладки, неизвестно"]) holds(words(tree), part);
  for (const part of ["в порядке", "Выкладок ещё не было", "Все Тикеты"]) lacks(tree, part);
  same(words(chip(cm(bare))), "○ | spruce-vcs: выкладки неизвестны | ждут выкладки: неизвестно, остановлены ли выкладки, неизвестно");
}

export function test_partial_data_are_shown_with_what_is_missing(): void {
  const missing = [{ part: "repositories", reason: "busy" }];
  const cut = repo({ undeployed: tickets(30), undeployed_whole: false });
  const tree = view({ now: 1, lang: "ru", deploys: { state: "partial", data: known([cut], { missing, left_out: 2 }), missing } });
  holds(words(tree), "Показано не всё | Данных нет: другие Репозитории: CM ещё читает их. | Не поместилось Репозиториев: 2.");
  holds(words(tree), "Не меньше **30** Тикетов");
  holds(words(tree), "…и ещё не меньше 20");
  same([has(tree, "deploy-178"), labels(tree)], [true, "Выложить"]);
  // Обрезанный до пустого список Репозиториев не «пусто».
  holds(words(view({ now: 1, lang: "ru", deploys: { state: "ready", data: known([], { left_out: 1 }) } })), "Выкладки неизвестны");
  holds(words(view({ now: 1, lang: "ru", deploys: { state: "empty", data: known([]) } })), "Репозиториев нет");
}
