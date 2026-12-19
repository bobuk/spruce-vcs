Панель выкладок

Write the panel `.cm/luau/ui/deploys.luau` of the Repository spruce-vcs (a Project panel: it gets the facts of every Repository of the Project).

Goal: Show whether deploys are held or failing, the 5 newest deploys with state, commit, Ticket count and how long each took, the Tickets in main that wait for a deploy (up to 10 listed), and a «Выложить» button that asks for confirmation (only when the deploy command is confirmed). Add a _test.luau sibling.

Why the Foreman proposes it: on 2026-12-16 the person asked whether deploys were fixed and if they could reopen them, then «теперь можно?», noticed a deploy had started by itself, and asked «почему выкладка идет так долго?»; deploy #178 took 2108 s against about 480 s before

How:
1. Read `cm luau guide` first: the facts a panel gets, its plan elements, the actions and the sandbox.
2. Put the logic in functions of the module and test them in `.cm/luau/ui/deploys_test.luau` (`test_*` functions on hand-made facts).
3. Before you finish, run `cm luau check 10 ui/deploys.luau` in your working folder: the Merge train's check and the panel's `view` on the live facts. Fix every problem it names.
4. Change nothing outside `.cm/luau/`.

Criteria: `cm luau check 10 ui/deploys.luau` says `ok`; the panel shows the goal on the live facts; every button has its `on_<id>` handler.

A draft from the Foreman, checked on the live facts; start from it and change what the goal needs:

```luau
--!strict
local M = {}

local function stepState(s: string): string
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

local function took(d: any): string
	if d.started_at and d.ended_at then
		return ` in {d.ended_at - d.started_at} s`
	elseif d.started_at then
		return " (running)"
	end
	return ""
end

function M.view(f: any): { any }
	local plan: { any } = { { kind = "title", text = `Выкладки {f.repository.name}` } }
	local dep = f.deploy
	local health = if dep.held
		then "**Выкладки остановлены** (held)."
		elseif dep.fails_in_row > 0 then `**{dep.fails_in_row}** неудачных выкладок подряд.`
		else "Выкладки в порядке."
	table.insert(plan, { kind = "text", markdown = health })

	local steps = {}
	for _, d in f.deploys do
		local detail = `{string.sub(d.commit, 1, 8)}, Tickets: {d.tickets}{took(d)}`
		if d.state == "nothing_to_release" then
			detail = `nothing to release: {d.version} is out`
		end
		table.insert(steps, { name = `#{d.id}: {d.state}`, state = stepState(d.state), detail = detail })
	end
	if #steps > 0 then
		table.insert(plan, { kind = "steps", steps = steps })
	else
		table.insert(plan, { kind = "text", markdown = "Выкладок ещё не было." })
	end

	local n = #f.undeployed
	local lines = { `**{n}** Tickets в main ждут выкладки.` }
	for i, t in f.undeployed do
		if i > 10 then
			break
		end
		table.insert(lines, `- {t.ticket}: {t.title}`)
	end
	table.insert(plan, { kind = "text", markdown = table.concat(lines, "\n") })

	if f.repository.deploy_command then
		table.insert(plan, { kind = "button", id = "ship", label = "Выложить", confirm = true })
	end
	return plan
end

function M.on_ship(_f: any, _form: any): { any }
	return { { kind = "deploy" } }
end

return M
```