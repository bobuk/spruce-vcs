// Панель выкладок: остановлены ли выкладки или падают, 5 последних выкладок (состояние, коммит,
// сколько Тикетов, сколько шла), Тикеты в main, что ждут выкладки, и кнопка «Выложить».
// Это панель Проекта: другие Репозитории Проекта показаны строкой каждый.
// Чего CM не дал прочитать, о том сказано «неизвестно»: это не «пусто» и не «в порядке».

import type { Cm, DeployRow, MissingPart, ProjectDeploys, RepositoryDeploys } from "cm:types/api";
import { Badge, Button, Buttons, Card, Chip, Empty, Failure, Heading, List, Markdown, Note, Row, type State } from "cm:lib/panel_ui";
import { reason, short } from "cm:lib/panel_words";

export const panel = {
  title: "Выкладки",
  description: "Последние выкладки, что ждёт выкладки, и остановлены ли они.",
  reads: ["deploys"],
  actions: ["deploy"],
  sees: { deploys: "Выкладки и невыложенные Тикеты каждого Репозитория Проекта, и остановлены ли выкладки." },
  does: { ship: "«Выложить» просит CM выложить main этого Репозитория. Сначала CM переспросит." },
};

const MAX_DEPLOYS = 5;
const MAX_UNDEPLOYED = 10;
/** Выкладка «долгая», когда она шла больше чем вдвое дольше обычной (медиана других). */
const SLOW_FACTOR = 2;
/** Ожидание начала короче этого, в секундах, не показано. */
const LONG_WAIT = 60;
/** Самое длинное название строки, в знаках. */
const MAX_TITLE = 300;

type Mark = { readonly state: State; readonly text: string };

const STATES: ReadonlyMap<string, Mark> = new Map<string, Mark>([
  ["waiting", { state: "waiting", text: "ждёт" }],
  ["running", { state: "waiting", text: "идёт" }],
  ["passed", { state: "good", text: "выложена" }],
  ["rolled_back", { state: "bad", text: "откачена" }],
  ["rollback_failed", { state: "bad", text: "упала, откат не удался" }],
  ["no_rollback", { state: "bad", text: "упала, откатывать не на что" }],
  ["unknown", { state: "waiting", text: "результат неизвестен" }],
  ["held", { state: "bad", text: "остановлена" }],
  ["cancelled", { state: "waiting", text: "отменена" }],
  ["nothing_to_release", { state: "good", text: "нечего выкладывать" }],
]);
const markOf = (d: DeployRow): Mark => STATES.get(d.state) ?? { state: "waiting", text: d.state };

/** Сколько секунд шла выкладка; `undefined`, когда она не началась или не кончилась. */
function seconds(d: DeployRow): number | undefined {
  return d.started_at === undefined || d.ended_at === undefined ? undefined : Math.max(0, d.ended_at - d.started_at);
}

/** 2108 -> «35 мин 8 с», 61 -> «1 мин 1 с», 5 -> «5 с», 3700 -> «1 ч 1 мин». */
export function duration(secs: number): string {
  const s = Math.floor(secs);
  const pair = (big: number, unit: string, small: number, smallUnit: string): string =>
    small === 0 ? `${big} ${unit}` : `${big} ${unit} ${small} ${smallUnit}`;
  if (s < 60) return `${s} с`;
  if (s < 3600) return pair(Math.floor(s / 60), "мин", s % 60, "с");
  return pair(Math.floor(s / 3600), "ч", Math.floor((s % 3600) / 60), "мин");
}

/** Медиана времени удачных выкладок, кроме `skip`; `undefined`, когда их нет. */
function typical(deploys: readonly DeployRow[], skip: DeployRow): number | undefined {
  const all = deploys
    .filter((d) => d.id !== skip.id && d.state === "passed")
    .map(seconds)
    .filter((s) => s !== undefined)
    .toSorted((a, b) => a - b);
  const high = all[Math.floor(all.length / 2)];
  const low = all[Math.floor((all.length - 1) / 2)];
  return low === undefined || high === undefined ? undefined : (low + high) / 2;
}

/** Строка о выкладке `d` среди `deploys`. */
export function detail(d: DeployRow, deploys: readonly DeployRow[]): string {
  const parts = [d.commit === "" ? "коммит неизвестен" : d.commit.slice(0, 8), `Тикетов: ${d.tickets}`];
  if (d.state === "nothing_to_release") {
    parts.push(d.version === "" ? "эта версия уже вышла" : `${d.version} уже вышла`);
    return parts.join(", ");
  }
  const took = seconds(d);
  if (took !== undefined) {
    const usual = d.state === "passed" ? typical(deploys, d) : undefined;
    const slow = usual !== undefined && usual > 0 && took > SLOW_FACTOR * usual;
    parts.push(`шла ${duration(took)}${slow ? ` — долго, обычно ${duration(usual)}` : ""}`);
  } else if (d.state === "running") parts.push("идёт сейчас");
  else if (d.state === "waiting") parts.push("ещё не началась");
  if (d.started_at !== undefined && d.started_at - d.created_at >= LONG_WAIT)
    parts.push(`ждала начала ${duration(d.started_at - d.created_at)}`);
  return parts.join(", ");
}

// Правила состояния: одни для всей панели, для строки другого Репозитория и для чипа.

/** Что не так с выкладками: остановка важнее неудач подряд. */
function trouble(e: RepositoryDeploys): (Mark & { readonly long: string }) | undefined {
  if (e.deploy === undefined) return undefined;
  const { held, fails_in_row: fails } = e.deploy;
  if (held)
    return { state: "bad", text: "остановлены", long: "**Выкладки остановлены** (held): новые не начнутся, пока их не откроют." };
  if (fails > 0)
    return { state: "bad", text: `падают (${fails} подряд)`, long: `**Выкладки падают:** ${fails} неудачных подряд.` };
  return undefined;
}

/** Последняя выкладка, или что её не было, или что о ней неизвестно. */
function latest(e: RepositoryDeploys): Mark {
  const last = e.deploys?.[0];
  if (last !== undefined) return { state: markOf(last).state, text: `#${last.id} ${markOf(last).text}` };
  return { state: "waiting", text: e.deploys_whole ? "выкладок не было" : "выкладки неизвестны" };
}

const UNSURE = "остановлены ли выкладки, неизвестно";
/** Почему состоянию нельзя верить до конца. */
const doubt = (e: RepositoryDeploys): string[] => (e.deploy === undefined ? [UNSURE] : []);

/** Сколько Тикетов ждут: обрезанный список даёт только наименьшее число. */
function waits(e: RepositoryDeploys): string {
  const n = e.undeployed?.length ?? 0;
  if (e.undeployed_whole) return `ждут выкладки: ${n}`;
  return n === 0 ? "ждут выкладки: неизвестно" : `ждут выкладки: не меньше ${n}`;
}

function health(e: RepositoryDeploys): string {
  if (e.deploy === undefined) return `**Не всё известно:** ${UNSURE}.`;
  const last = e.deploys?.[0];
  const now = last?.state === "running" || last?.state === "waiting" ? `; ${latest(e).text}` : "";
  return trouble(e)?.long ?? `Выкладки в порядке${now}.`;
}

/** Репозиторий этой панели: главный в Проекте, а у панели одного Репозитория он сам. */
const own = (all: ProjectDeploys): RepositoryDeploys | undefined =>
  all.alone ? all.repositories[0] : all.repositories.find((e) => e.repository.main);

function Deploys({ e }: { readonly e: RepositoryDeploys }) {
  const all = e.deploys ?? [];
  if (all.length > 0)
    return (
      <List id="deploys">
        {all.slice(0, MAX_DEPLOYS).map((d) => (
          <Row id={`deploy-${d.id}`} title={`#${d.id}`} detail={detail(d, all)} badge={<Badge {...markOf(d)} />} />
        ))}
      </List>
    );
  return e.deploys_whole
    ? <Empty title="Выкладок ещё не было." text="Первая появится здесь, как только её попросят." />
    : <Failure title="Выкладки неизвестны" text="CM не дал панели список выкладок." />;
}

function Undeployed({ e }: { readonly e: RepositoryDeploys }) {
  const all = e.undeployed ?? [];
  const whole = e.undeployed_whole;
  if (all.length === 0)
    return whole
      ? <Markdown text="Все Тикеты в main выложены." />
      : <Failure title="Ждут ли Тикеты выкладки, неизвестно" text="CM не дал панели список Тикетов." />;
  const left = all.length - MAX_UNDEPLOYED;
  return (
    <>
      <Markdown text={`${whole ? "" : "Не меньше "}**${all.length}** Тикетов в main ждут выкладки:`} />
      <List id="undeployed">
        {all.slice(0, MAX_UNDEPLOYED).map((t) => <Row id={`ticket-${t.ticket}`} title={short(`${t.ticket}: ${t.title}`, MAX_TITLE)} />)}
      </List>
      {left > 0 ? <Note text={`…и ещё ${whole ? "" : "не меньше "}${left}`} /> : null}
    </>
  );
}

function Others({ all }: { readonly all: readonly RepositoryDeploys[] }) {
  return (
    <>
      <Heading text="Другие Репозитории" />
      <List id="repositories">
        {all.map((e) => {
          const wrong = trouble(e);
          return (
            <Row id={`repository-${e.repository.id}`} title={short(e.repository.name, MAX_TITLE)} detail={[latest(e).text, waits(e), ...doubt(e)].join(", ")}
              badge={wrong ? <Badge state={wrong.state} text={wrong.text} /> : null} />
          );
        })}
      </List>
    </>
  );
}

const PARTS: ReadonlyMap<string, string> = new Map([["repositories", "другие Репозитории"]]);
const lost = (missing: readonly MissingPart[]): string =>
  missing.map((m) => `${PARTS.get(m.part) ?? m.part}: ${reason("ru", m.reason)}`).join("; ");

export function view({ deploys }: Cm<"deploys">) {
  if (deploys.state === "failed" || deploys.state === "missing")
    return <Failure title="Выкладки неизвестны" text={`Данных нет: ${reason("ru", deploys.reason)}.`} />;
  const all = deploys.data;
  const missing = deploys.state === "partial" ? deploys.missing : all.missing;
  const e = own(all);
  const others = all.repositories.filter((r) => r !== e);
  const gaps = (
    <>
      {missing.length > 0 ? <Failure title="Показано не всё" text={`Данных нет: ${lost(missing)}.`} /> : null}
      {all.left_out > 0 ? <Note text={`Не поместилось Репозиториев: ${all.left_out}.`} /> : null}
    </>
  );
  if (e === undefined)
    return (
      <Card>
        {gaps}
        {deploys.state === "empty"
          ? <Empty title="Репозиториев нет" text="В Проекте нет ни одного Репозитория." />
          : <Failure title="Выкладки неизвестны" text="В данных нет Репозитория этой панели." />}
      </Card>
    );
  return (
    <Card>
      <Heading text={e.repository.name} />
      {gaps}
      <Markdown text={health(e)} />
      <Deploys e={e} />
      <Undeployed e={e} />
      {others.length > 0 ? <Others all={others} /> : null}
      {/* Без `repo` CM выкладывает Репозиторий самой панели; «Точно?» перед выкладкой CM спрашивает сам. */}
      {e.repository.deploy_command ? <Buttons><Button id="ship" label="Выложить" on={() => ({ kind: "deploy" })} /></Buttons> : null}
    </Card>
  );
}

export function chip({ deploys }: Cm<"deploys">) {
  const e = "data" in deploys ? own(deploys.data) : undefined;
  if (e === undefined) return <Chip state="waiting" text={panel.title} note="нет данных" />;
  const now = trouble(e) ?? latest(e);
  // Пока неизвестно, остановлены ли выкладки, чип не зелёный.
  const state = e.deploy === undefined && now.state === "good" ? "waiting" : now.state;
  return <Chip state={state} text={`${e.repository.name}: ${now.text}`} note={[waits(e), ...doubt(e)].join(", ")} />;
}
