--!strict
-- Панель выкладок: остановлены ли выкладки или падают, 5 последних выкладок (состояние, коммит,
-- сколько Тикетов, сколько шла), Тикеты в main, что ждут выкладки, и кнопка «Выложить».
-- Это панель Проекта: другие Репозитории Проекта показаны строкой каждый.
local M = {}

local MAX_UNDEPLOYED = 10
-- Выкладка «долгая», когда она шла больше чем вдвое дольше обычной (медиана других).
local SLOW_FACTOR = 2

local STATE_NAMES: { [string]: string } = {
	waiting = "ждёт",
	running = "идёт",
	passed = "выложена",
	rolled_back = "откачена",
	held = "остановлена",
	cancelled = "отменена",
	nothing_to_release = "нечего выкладывать",
}

-- The step state of a deploy state.
function M.stepState(s: string): string
	if s == "passed" or s == "nothing_to_release" then
		return "done"
	elseif s == "running" then
		return "running"
	elseif s == "waiting" then
		return "waiting"
	elseif s == "rolled_back" or s == "held" then
		return "failed"
	end
	return "skipped"
end

function M.stateName(s: string): string
	return STATE_NAMES[s] or s
end

-- How long a deploy ran in seconds, or nil when it has not ended.
function M.seconds(d: any): number?
	if d.started_at and d.ended_at then
		return math.max(0, d.ended_at - d.started_at)
	end
	return nil
end

-- 2108 -> "35 мин 8 с", 61 -> "1 мин 1 с", 5 -> "5 с", 3700 -> "1 ч 1 мин".
function M.duration(secs: number): string
	local s = math.floor(secs)
	if s < 60 then
		return `{s} с`
	elseif s < 3600 then
		local m, r = s // 60, s % 60
		return if r == 0 then `{m} мин` else `{m} мин {r} с`
	end
	local h, m = s // 3600, (s % 3600) // 60
	return if m == 0 then `{h} ч` else `{h} ч {m} мин`
end

-- The median run time of the passed deploys other than `skip`, or nil when there are none.
function M.typical(deploys: { any }, skip: any): number?
	local xs = {}
	for _, d in deploys do
		local s = M.seconds(d)
		if d ~= skip and d.state == "passed" and s then
			table.insert(xs, s)
		end
	end
	if #xs == 0 then
		return nil
	end
	table.sort(xs)
	local mid = (#xs + 1) // 2
	return if #xs % 2 == 1 then xs[mid] else (xs[mid] + xs[mid + 1]) / 2
end

-- The detail line of one deploy step.
function M.detail(d: any, deploys: { any }): string
	local parts = { string.sub(d.commit, 1, 8), `Тикетов: {d.tickets}` }
	if d.state == "nothing_to_release" then
		table.insert(parts, if d.version ~= "" then `{d.version} уже вышла` else "эта версия уже вышла")
		return table.concat(parts, ", ")
	end
	local s = M.seconds(d)
	if s then
		local took = `шла {M.duration(s)}`
		local usual = M.typical(deploys, d)
		if d.state == "passed" and usual and usual > 0 and s > SLOW_FACTOR * usual then
			took ..= ` — долго, обычно {M.duration(usual)}`
		end
		table.insert(parts, took)
	elseif d.state == "running" then
		table.insert(parts, "идёт сейчас")
	elseif d.state == "waiting" then
		table.insert(parts, "ещё не началась")
	end
	if d.started_at and d.created_at and d.started_at - d.created_at >= 60 then
		table.insert(parts, `ждала начала {M.duration(d.started_at - d.created_at)}`)
	end
	return table.concat(parts, ", ")
end

-- Held, failing, or fine: one markdown line.
function M.health(dep: any, deploys: { any }): string
	if dep.held then
		return "**Выкладки остановлены** (held): новые не начнутся, пока их не откроют."
	elseif dep.fails_in_row > 0 then
		return `**Выкладки падают:** {dep.fails_in_row} неудачных подряд.`
	end
	local last = deploys[1]
	if last and (last.state == "running" or last.state == "waiting") then
		return `Выкладки в порядке; #{last.id} {M.stateName(last.state)}.`
	end
	return "Выкладки в порядке."
end

function M.steps(deploys: { any }): { any }
	local steps = {}
	for _, d in deploys do
		table.insert(steps, {
			name = `#{d.id}: {M.stateName(d.state)}`,
			state = M.stepState(d.state),
			detail = M.detail(d, deploys),
		})
	end
	return steps
end

function M.undeployedText(undeployed: { any }): string
	local n = #undeployed
	if n == 0 then
		return "Все Тикеты в main выложены."
	end
	local lines = { `**{n}** Тикетов в main ждут выкладки:` }
	for i, t in undeployed do
		if i > MAX_UNDEPLOYED then
			table.insert(lines, `- …и ещё {n - MAX_UNDEPLOYED}`)
			break
		end
		table.insert(lines, `- {t.ticket}: {t.title}`)
	end
	return table.concat(lines, "\n")
end

-- One line for another Repository of the Project.
function M.repoLine(r: any): string
	local parts = { `**{r.repository.name}**` }
	if r.deploy.held then
		table.insert(parts, "остановлены")
	elseif r.deploy.fails_in_row > 0 then
		table.insert(parts, `падают ({r.deploy.fails_in_row} подряд)`)
	end
	local last = r.deploys[1]
	if last then
		table.insert(parts, `#{last.id} {M.stateName(last.state)}`)
	else
		table.insert(parts, "выкладок не было")
	end
	table.insert(parts, `ждут выкладки: {#r.undeployed}`)
	return "- " .. table.concat(parts, ", ")
end

function M.view(f: any): { any }
	local plan: { any } = { { kind = "title", text = `Выкладки {f.repository.name}` } }
	table.insert(plan, { kind = "text", markdown = M.health(f.deploy, f.deploys) })

	if #f.deploys > 0 then
		table.insert(plan, { kind = "steps", steps = M.steps(f.deploys) })
	else
		table.insert(plan, { kind = "text", markdown = "Выкладок ещё не было." })
	end

	table.insert(plan, { kind = "text", markdown = M.undeployedText(f.undeployed) })

	local others = {}
	for _, r in f.repositories or {} do
		if r.repository.id ~= f.repository.id then
			table.insert(others, M.repoLine(r))
		end
	end
	if #others > 0 then
		table.insert(plan, { kind = "text", markdown = "Другие Репозитории:\n" .. table.concat(others, "\n") })
	end

	if f.repository.deploy_command then
		table.insert(plan, { kind = "button", id = "ship", label = "Выложить", confirm = true })
	end
	return plan
end

function M.on_ship(_f: any, _form: any): { any }
	return { { kind = "deploy" } }
end

return M
