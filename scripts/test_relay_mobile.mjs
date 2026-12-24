// The browser part of test_relay_mobile.sh, which prepares what is used here.
import { execFileSync, spawn } from 'node:child_process';
import { appendFileSync, mkdirSync, mkdtempSync, realpathSync, rmSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { tmpdir } from 'node:os';
import { join } from 'node:path';

const { RELAY_KIT: kit, SPRUCE: spruce, SHOTS: shots } = process.env;
if (!kit || !spruce) throw new Error('run scripts/test_relay_mobile.sh');
const { chromium } = createRequire(join(kit, 'source/package.json'))('playwright-core');

const WIDTHS = [320, 390];
/** The smallest side of what a finger has to hit, in CSS pixels. */
const FINGER = 40;
const END = 'the-end-of-the-long-line';

const home = realpathSync(mkdtempSync(join(tmpdir(), 'spruce-relay-mobile-')));
const running = [];
const passed = Object.fromEntries(WIDTHS.map((w) => [w, 0]));
let width = WIDTHS[0];

function check(good, what) {
  if (!good) throw new Error(`at ${width} px: ${what}`);
  passed[width] += 1;
}

async function until(f, what) {
  const end = Date.now() + 15_000;
  for (;;) {
    const got = await f();
    if (got) return got;
    if (Date.now() > end) throw new Error(`at ${width} px it never came: ${what}`);
    await new Promise((go) => setTimeout(go, 50));
  }
}

// ---------- the computer ----------

const env = { ...process.env, HOME: home, GIT_CONFIG_GLOBAL: join(home, 'gitconfig'), GIT_CONFIG_NOSYSTEM: '1' };
for (const k of ['XDG_STATE_HOME', 'XDG_CONFIG_HOME', 'SPRUCE_SAFE']) delete env[k];
const run = (dir, ...args) => JSON.parse(execFileSync(spruce, ['--json', ...args], { cwd: dir, env, encoding: 'utf8' }));

/** A program that goes on; gives the first match of `ready` in what it says. */
function start(program, args, cwd, ready) {
  const child = spawn(program, args, { cwd, env, stdio: ['ignore', 'pipe', 'pipe'] });
  running.push(child);
  return new Promise((ok, no) => {
    let said = '';
    const hear = (d) => {
      said += d;
      const m = ready.exec(said);
      if (m) ok(m[1]);
    };
    child.stdout.on('data', hear);
    child.stderr.on('data', hear);
    child.once('error', no);
    child.once('exit', () => no(new Error(`${program} stopped: ${said}`)));
  });
}

const FOLDERS = 'a-folder-with-quite-a-long-name/and-another-one-inside-of-it/that-goes-on-for-a-while';

function repository(name) {
  const dir = join(home, name);
  run(home, 'init', name, '--local-main');
  mkdirSync(join(dir, FOLDERS), { recursive: true });
  const long = join(FOLDERS, 'a_file_with_a_name_that_does_not_end_soon.rs');
  const code = (word) => `fn main() {\n    let ${word} = "${'word '.repeat(60)}${END}";\n    println!("{${word}}");\n}\n`;
  run(dir, 'start', '--name', 'base', 'The file as it was');
  writeFileSync(join(dir, long), code('before'));
  run(dir, 'finish', '--desc', 'The file as it was');
  run(dir, 'merge', 'base');
  run(dir, 'start', '--name', 'greeting', `Say hello from ${name}, in a sentence that takes more than one line on a phone`);
  writeFileSync(join(dir, long), code('after'));
  run(dir, 'journal', 'record', '--type', 'tool', '--session', 'demo-session', '--summary', 'Changed the greeting');
  run(dir, 'finish', '--desc', `Say hello from ${name}\n\nThe greeting changes in \`${long}\`.`);
  run(dir, 'check', 'record', 'unit tests', '--outcome', 'success');
  run(dir, 'review', 'greeting', '--comment', 'Is this the right word?', '--at', `${long}:2`);
  run(dir, 'switch', '--detach');
  return { dir, long };
}

// ---------- the page ----------

/** What is wrong with how the page lies, as sentences. Runs in the page. */
function layout(finger) {
  const wrong = [];
  const say = (e) => `<${e.tagName.toLowerCase()}${e.className ? ` class="${e.className}"` : ''}> ${(e.textContent || e.getAttribute('aria-label') || '').trim().slice(0, 40)}`;
  const wide = document.documentElement.clientWidth;
  if (document.documentElement.scrollWidth > wide || document.body.scrollWidth > wide) {
    const all = [...document.body.querySelectorAll('*')].filter((e) => e.getBoundingClientRect().right > wide + 0.5);
    wrong.push(`the page is ${document.documentElement.scrollWidth} wide: ${all.slice(0, 4).map(say).join(', ')}`);
  }
  const shown = (e) => e.checkVisibility({ visibilityProperty: true }) && e.getBoundingClientRect().width > 0;
  const controls = [...document.querySelectorAll('button, textarea, select, input:not([type=hidden]), a.switch, a.button, nav a')].filter(shown);
  const inScroller = (e) => e.closest('nav, .tabs');
  const boxes = [];
  for (const e of controls) {
    e.scrollIntoView({ block: 'center', inline: 'center' });
    const b = e.getBoundingClientRect();
    // a label makes its button bigger
    const tick = e.type === 'radio' || e.type === 'checkbox';
    const target = (tick && e.closest('label')?.getBoundingClientRect()) || b;
    if (target.height < finger || target.width < finger) wrong.push(`${say(e)} is ${target.width}x${target.height}`);
    if (b.left < -0.5 || b.right > wide + 0.5) wrong.push(`${say(e)} goes out of the screen`);
    const top = document.elementFromPoint(b.left + b.width / 2, b.top + b.height / 2);
    if (!top || !(e === top || e.contains(top))) wrong.push(`${say(e)} lies under ${top ? say(top) : 'nothing'}`);
    if (!inScroller(e)) boxes.push([e, new DOMRect(b.x + scrollX, b.y + scrollY, b.width, b.height)]);
    if (/^(textarea|input)$/i.test(e.tagName) && !tick && !e.readOnly && parseFloat(getComputedStyle(e).fontSize) < 16) {
      wrong.push(`${say(e)} makes a phone zoom in`);
    }
  }
  // the name of the repository can be read, from its first letter to its last
  const name = document.querySelector('.brand span:last-child');
  if (name) {
    name.scrollIntoView({ block: 'center' });
    const b = name.getBoundingClientRect();
    for (const x of [b.left + 1, b.right - 1]) {
      const top = document.elementFromPoint(x, b.top + b.height / 2);
      if (top !== name) wrong.push(`the name of the repository lies under ${top ? say(top) : 'nothing'}`);
    }
    if (name.scrollWidth > name.clientWidth + 1) wrong.push('the name of the repository is cut');
  }
  // what stands between the lines of code stays in its frame
  for (const frame of document.querySelectorAll('.lt, .compose')) {
    const edge = frame.getBoundingClientRect().right;
    const out = [...frame.querySelectorAll('*')].filter((e) => shown(e) && !e.closest('.snip') && e.getBoundingClientRect().right > edge + 0.5);
    if (edge > 0 && out.length > 0) wrong.push(`${say(out[0])} goes out of its thread`);
  }
  const sticky = (e) => e.closest('header.top');
  boxes.forEach(([a, x], i) => boxes.slice(i + 1).forEach(([b, y]) => {
    if (Boolean(sticky(a)) !== Boolean(sticky(b))) return;
    // (the header moves with the page: compared where it is on the screen)
    const [p, q] = sticky(a) ? [a.getBoundingClientRect(), b.getBoundingClientRect()] : [x, y];
    if (p.left < q.right - 0.5 && q.left < p.right - 0.5 && p.top < q.bottom - 0.5 && q.top < p.bottom - 0.5) wrong.push(`${say(a)} lies over ${say(b)}`);
  }));
  scrollTo(0, 0);
  return { wrong, controls: controls.length };
}

/** Every block with code scrolls inside of itself to the end of its longest line, and the page stays. Runs in the page. */
function longLines(end) {
  const found = [];
  for (const block of document.querySelectorAll('.diff-scroll')) {
    if (!block.checkVisibility()) continue;
    const cell = [...block.querySelectorAll('td.c')].find((c) => c.textContent.includes(end));
    if (!cell) continue;
    cell.scrollIntoView({ block: 'center' });
    const text = document.createTreeWalker(cell, NodeFilter.SHOW_TEXT);
    let node, last;
    while ((node = text.nextNode())) if (node.textContent.includes(end)) last = node;
    const range = document.createRange();
    const at = last.textContent.indexOf(end) + end.length;
    range.setStart(last, at - 1);
    range.setEnd(last, at);
    const box = block.getBoundingClientRect();
    const where = () => range.getBoundingClientRect();
    block.scrollLeft += where().right - box.right + 20;
    const after = where();
    found.push({
      seen: after.right <= box.right + 0.5 && after.left >= box.left - 0.5,
      inside: box.left >= -0.5 && box.right <= document.documentElement.clientWidth + 0.5,
      page: scrollX === 0,
      scrolls: block.scrollWidth > block.clientWidth,
      wraps: cell.getBoundingClientRect().height > 60,
    });
    block.scrollLeft = 0;
  }
  return found;
}

/** The page with its styles. */
const loaded = (frame) => frame.waitForFunction(() => document.readyState === 'complete' && document.styleSheets.length > 0);

async function lies(frame, what) {
  await loaded(frame);
  const { wrong, controls } = await frame.evaluate(layout, FINGER);
  check(wrong.length === 0, `${what}:\n  ${wrong.join('\n  ')}`);
  check(controls > 0, `${what} has something to press`);
}

async function shoot(page, name) {
  if (!shots) return;
  // the name of this computer is nobody's business
  await page.evaluate(() => document.querySelectorAll('#computers button').forEach((b) => (b.textContent = 'My computer')));
  await page.screenshot({ path: join(shots, `${name}-${width}.png`) });
}

// ---------- the run ----------

async function phone(browser, url, repositories, code) {
  const context = await browser.newContext({ viewport: { width, height: 780 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true });
  context.setDefaultTimeout(15_000);
  const page = await context.newPage();
  await page.goto(url);
  await page.locator('#code').fill(code);
  await page.locator('#device').fill(`Phone ${width}`);
  await page.locator('#submit').tap();
  const inside = page.frameLocator('iframe:not([hidden])');
  await inside.locator('#repositories').waitFor();
  const frame = await (await page.locator('iframe:not([hidden])').elementHandle()).contentFrame();
  await loaded(frame);
  const at = (path) => until(() => new URL(frame.url()).pathname.endsWith(path), `the page ${path}`);
  const open = async (address, path) => {
    await frame.evaluate((to) => location.assign(to), address + path);
    await at(path.split('?')[0]);
    await frame.locator('footer').waitFor();
    await loaded(frame);
  };

  // the list, and into a repository with a finger
  const rows = await frame.locator('a.row .title').allTextContents();
  check(rows.join() === 'alpha,beta', `the list has ${rows}`);
  for (const box of await frame.locator('a.row').all()) check((await box.boundingBox()).height >= FINGER, 'a repository is easy to hit');
  check((await frame.evaluate(layout, FINGER)).wrong.length === 0, 'the list fits');
  await shoot(page, 'repositories');
  await frame.locator('a.row', { hasText: 'alpha' }).tap();
  await frame.locator('.brand', { hasText: 'alpha' }).waitFor();
  await loaded(frame);
  const alpha = new URL(frame.url()).pathname.replace(/\/$/, '');
  check(await frame.evaluate(() => getComputedStyle(document.querySelector('.row')).display === 'grid'), 'the styles are there');

  for (const path of ['/', '/branches', '/history', '/journal', '/session/demo-session', '/tree', '/ops', '/search?q=greeting', '/usage']) {
    await open(alpha, path);
    await lies(frame, path);
  }
  const { long } = repositories.alpha;
  await open(alpha, `/tree/greeting/${long}`);
  await lies(frame, 'a file');

  // the search, from the field on every page
  await frame.locator('form.search input').first().fill('Changed the greeting');
  await frame.locator('form.search input').first().press('Enter');
  await at('/search');
  await frame.locator('main a.row', { hasText: 'Changed the greeting' }).first().waitFor();
  check(new URL(frame.url()).pathname === `${alpha}/search`, 'the search stays in its repository');

  // the change, both ways to compare
  for (const view of ['unified', 'split']) {
    await open(alpha, `/branch/greeting?view=${view}`);
    await lies(frame, `the change, ${view}`);
    const blocks = await frame.evaluate(longLines, END);
    check(blocks.length > 0, `${view}: there is a long line`);
    for (const b of blocks) {
      check(b.seen && b.inside && b.page, `${view}: a long line is read to its end inside its block: ${JSON.stringify(b)}`);
      check(b.scrolls || b.wraps, `${view}: it scrolls or wraps`);
    }
    await frame.evaluate(() => document.querySelector('.file').scrollIntoView());
    await shoot(page, `change-${view}`);
  }

  // answer in the discussion on the line
  await open(alpha, '/branch/greeting');
  const thread = frame.locator('.lt', { hasText: 'Is this the right word?' }).first();
  await thread.scrollIntoViewIfNeeded();
  if (!(await thread.locator('textarea').isVisible())) await thread.locator('summary').first().tap();
  await shoot(page, 'discussion');
  const reply = `It is, says the phone of ${width} pixels`;
  await thread.locator('textarea').fill(reply);
  await thread.locator('button', { hasText: 'Reply' }).first().tap();
  await frame.locator('.flash').waitFor();
  await frame.locator('.lt', { hasText: reply }).first().waitFor();
  await lies(frame, 'after the reply');
  const kept = (name) => execFileSync('git', ['grep', '-h', '', 'refs/spruce/branches/greeting'], { cwd: repositories[name].dir, env, encoding: 'utf8' });
  check(kept('alpha').includes(reply) && !kept('beta').includes(reply), 'the reply is in alpha and only there');

  // a new thread: hit the number of a line, write, send
  await loaded(frame);
  const number = frame.locator('table.diff td.n a').last();
  await number.scrollIntoViewIfNeeded();
  await number.tap();
  await frame.locator('.compose textarea').waitFor();
  await lies(frame, 'the form for a line');
  const note = `A note from ${width} pixels`;
  await frame.locator('.compose textarea').fill(note);
  await shoot(page, 'compose');
  await frame.locator('.compose button').first().tap();
  await frame.locator('.lt', { hasText: note }).first().waitFor();
  check(kept('alpha').includes(note), 'the note is in alpha');

  // the other repository
  await frame.evaluate(() => scrollTo(0, 0));
  await frame.locator('a.switch').tap();
  await frame.locator('#repositories').waitFor();
  await frame.locator('a.row', { hasText: 'beta' }).tap();
  await frame.locator('.brand', { hasText: 'beta' }).waitFor();
  check(!new URL(frame.url()).pathname.startsWith(alpha), 'another repository, another address');
  await frame.locator('a.row', { hasText: 'Say hello from beta' }).first().tap();
  await frame.locator('h1', { hasText: 'Say hello from beta' }).waitFor();
  check(!(await frame.content()).includes(note), 'nothing of alpha in beta');
  await context.close();
}

/** The page at the computer: it opens in a small window too. */
async function local(browser, port) {
  const context = await browser.newContext({ viewport: { width, height: 780 }, deviceScaleFactor: 2, isMobile: true, hasTouch: true });
  context.setDefaultTimeout(15_000);
  const page = await context.newPage();
  await page.goto(`http://127.0.0.1:${port}/relay`);
  await lies(page, 'the local page');
  await page.locator('#pair button').tap();
  await page.locator('svg.qr').waitFor();
  await lies(page, 'the local page with a code');
  const qr = await page.locator('svg.qr').boundingBox();
  check(qr.width >= 200 && qr.x >= 0 && qr.x + qr.width <= width, 'the QR code is whole');
  await shoot(page, 'local');
  await context.close();
}

let browser;
try {
  writeFileSync(env.GIT_CONFIG_GLOBAL, '[user]\n\tname = Tester\n\temail = t@example.com\n[init]\n\tdefaultBranch = main\n[core]\n\tfsmonitor = false\n');
  const repositories = Object.fromEntries(['alpha', 'beta'].map((n) => [n, repository(n)]));
  const relay = await start(join(kit, 'target/debug/blindrelay'),
    ['--listen', '127.0.0.1:0', '--app', `127.0.0.1=${join(kit, 'shell')}`, '--connects-per-minute', '600'], home, /listening on (127\.0\.0\.1:\d+)/);
  mkdirSync(join(home, '.config/spruce'), { recursive: true });
  appendFileSync(join(home, '.config/spruce/config.toml'), `[relay]\nservice = "ws://${relay}"\n`);
  run(home, 'serve', 'relay', 'enable');
  run(home, 'serve', 'relay', 'add', 'alpha', 'beta');
  const serve = (n) => start(spruce, ['serve', '--port', '0', '--fetch-interval', '0'], join(home, n), /at http:\/\/127\.0\.0\.1:(\d+)\//);
  const [port] = await Promise.all(['alpha', 'beta'].map(serve));
  await until(() => {
    const s = run(home, 'serve', 'relay', 'status');
    return s.connection === 'connected' && s.repositories.every((r) => r.viewer);
  }, 'the connection');
  browser = await chromium.launch();
  for (width of WIDTHS) {
    await phone(browser, `http://${relay}/`, repositories, run(home, 'serve', 'relay', 'pair', '--allow', 'act').code);
    await local(browser, port);
  }
  console.log(`browser checks passed: ${WIDTHS.map((w) => `${passed[w]} at ${w} px`).join(', ')}`);
} catch (e) {
  console.error(e);
  process.exitCode = 1;
} finally {
  await browser?.close();
  await Promise.all(running.map((c) => c.exitCode !== null || new Promise((ok) => (c.once('close', ok), c.kill()))));
  rmSync(home, { recursive: true, force: true });
}
