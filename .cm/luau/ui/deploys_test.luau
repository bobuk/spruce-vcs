--!strict
local panel = require("ui/deploys")

local function deploy(id: number, state: string, took: number?, t: any?): any
	local o = t or {}
	local start = 1000 * id
	return {
		id = id,
		state = state,
		commit = o.commit or "b86981fb60007f8ffaaba2797c362f6a86349f7b",
		created_at = o.created_at or start,
		started_at = if state == "waiting" then nil else start,
		ended_at = if took then start + took else nil,
		tickets = o.tickets or 1,
		reason = o.reason or "",
		version = o.version or "",
	}
end

local function facts(t: any?): any
	local o = t or {}
	local repository = { id = 10, name = "spruce-vcs", deploy_command = o.no_command ~= true }
	local dep = { last_passed = "", held = o.held or false, fails_in_row = o.fails or 0 }
	local deploys = o.deploys
		or {
			deploy(178, "passed", 2108),
			deploy(142, "passed", 489, { tickets = 4 }),
			deploy(141, "nothing_to_release", 5, { version = "v0.5.0", reason = "release_next: v0.5.0" }),
			deploy(132, "passed", 473, { tickets = 7 }),
		}
	local undeployed = o.undeployed or {}
	return {
		project = { id = 3, slug = "spruce", name = "spruce" },
		repository = repository,
		deploy = dep,
		deploys = deploys,
		undeployed = undeployed,
		repositories = o.repositories or {
			{ repository = repository, deploy = dep, deploys = deploys, undeployed = undeployed },
		},
	}
end

local function find(els: { any }, kind: string, n: number?): any
	local seen = 0
	for _, e in els do
		if e.kind == kind then
			seen += 1
			if seen == (n or 1) then
				return e
			end
		end
	end
	return nil
end

local function has(s: string, sub: string): boolean
	return string.find(s, sub, 1, true) ~= nil
end

local function texts(els: { any }): string
	local out = {}
	for _, e in els do
		if e.kind == "text" then
			table.insert(out, e.markdown)
		end
	end
	return table.concat(out, "\n")
end

local function undeployed(n: number): { any }
	local out = {}
	for i = 1, n do
		table.insert(out, { ticket = `r{i}#01`, title = `Ticket {i}` })
	end
	return out
end

return {
	test_durations_read_as_minutes_and_seconds = function()
		assert(panel.duration(5) == "5 с", panel.duration(5))
		assert(panel.duration(2108) == "35 мин 8 с", panel.duration(2108))
		assert(panel.duration(480) == "8 мин", panel.duration(480))
		assert(panel.duration(3700) == "1 ч 1 мин", panel.duration(3700))
	end,

	test_fine_deploys_say_so = function()
		local t = texts(panel.view(facts()))
		assert(has(t, "Выкладки в порядке."), t)
	end,

	test_held_deploys_are_shown_first = function()
		local plan = panel.view(facts({ held = true, fails = 2 }))
		assert(plan[1].kind == "title")
		assert(has(plan[2].markdown, "Выкладки остановлены"), plan[2].markdown)
	end,

	test_failing_deploys_show_how_many_in_a_row = function()
		local plan = panel.view(facts({ fails = 3 }))
		assert(has(plan[2].markdown, "3 неудачных подряд"), plan[2].markdown)
	end,

	test_each_deploy_has_state_commit_tickets_and_time = function()
		local steps = find(panel.view(facts()), "steps").steps
		assert(#steps == 4, `got {#steps}`)
		assert(steps[1].name == "#178: выложена" and steps[1].state == "done", steps[1].name)
		assert(has(steps[2].detail, "b86981fb, Тикетов: 4, шла 8 мин 9 с"), steps[2].detail)
		assert(not has(steps[2].detail, "долго"), steps[2].detail)
		assert(steps[3].state == "done" and steps[3].detail == "b86981fb, Тикетов: 1, v0.5.0 уже вышла", steps[3].detail)
	end,

	test_a_slow_deploy_is_compared_with_the_usual = function()
		local d = find(panel.view(facts()), "steps").steps[1].detail
		assert(has(d, "шла 35 мин 8 с — долго, обычно 8 мин 1 с"), d)
	end,

	test_running_waiting_and_failed_deploys = function()
		local f = facts({
			deploys = {
				deploy(5, "waiting", nil),
				deploy(4, "running", nil),
				deploy(3, "rolled_back", 60),
				deploy(2, "held", 10),
				deploy(1, "cancelled", nil),
			},
		})
		local plan = panel.view(f)
		assert(has(plan[2].markdown, "#5 ждёт"), plan[2].markdown)
		local steps = find(plan, "steps").steps
		assert(steps[1].state == "waiting" and has(steps[1].detail, "ещё не началась"), steps[1].detail)
		assert(steps[2].state == "running" and has(steps[2].detail, "идёт сейчас"), steps[2].detail)
		assert(steps[3].state == "failed" and steps[4].state == "failed")
		assert(steps[5].state == "skipped" and steps[5].name == "#1: отменена")
	end,

	test_a_long_wait_before_start_is_shown = function()
		local f = facts({ deploys = { deploy(7, "passed", 100, { created_at = 7000 - 300 }) } })
		local d = find(panel.view(f), "steps").steps[1].detail
		assert(has(d, "ждала начала 5 мин"), d)
	end,

	test_no_deploys_yet = function()
		local t = texts(panel.view(facts({ deploys = {} })))
		assert(has(t, "Выкладок ещё не было."), t)
		assert(find(panel.view(facts({ deploys = {} })), "steps") == nil)
	end,

	test_undeployed_lists_at_most_ten = function()
		local t = texts(panel.view(facts({ undeployed = undeployed(13) })))
		assert(has(t, "**13** Тикетов в main ждут выкладки"), t)
		assert(has(t, "- r10#01: Ticket 10"), t)
		assert(not has(t, "r11#01"), t)
		assert(has(t, "…и ещё 3"), t)
	end,

	test_ten_undeployed_have_no_more_line = function()
		local t = texts(panel.view(facts({ undeployed = undeployed(10) })))
		assert(has(t, "- r10#01: Ticket 10") and not has(t, "и ещё"), t)
	end,

	test_nothing_undeployed = function()
		local t = texts(panel.view(facts()))
		assert(has(t, "Все Тикеты в main выложены."), t)
	end,

	test_other_repositories_get_a_line_each = function()
		local f = facts()
		table.insert(f.repositories, {
			repository = { id = 11, name = "spruce-site" },
			deploy = { held = true, fails_in_row = 0 },
			deploys = { deploy(9, "held", 3) },
			undeployed = undeployed(2),
		})
		local t = texts(panel.view(f))
		assert(has(t, "- **spruce-site**, остановлены, #9 остановлена, ждут выкладки: 2"), t)
		assert(not has(t, "**spruce-vcs**"), t)
		assert(not has(texts(panel.view(facts())), "Другие Репозитории"))
	end,

	test_the_button_asks_and_needs_a_confirmed_command = function()
		local b = find(panel.view(facts()), "button")
		assert(b and b.id == "ship" and b.label == "Выложить" and b.confirm == true)
		assert(find(panel.view(facts({ no_command = true })), "button") == nil)
	end,

	test_ship_deploys = function()
		local a = panel.on_ship(facts(), {})
		assert(#a == 1 and a[1].kind == "deploy" and a[1].repo == nil)
	end,
}
