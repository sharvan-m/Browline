// A Claude Code status line command that keeps the 5-hour and weekly limits
// for Browline. Claude Code hands every status line command these numbers;
// only the percentages and reset times are kept, nothing else of the session.
//
//   node claude-usage.js <Browline's data folder> [your own status line script]
//
// With a script of your own, it gets the same input and its line is shown.
const fs = require('fs'), path = require('path'), { spawnSync } = require('child_process');
const [folder, own] = process.argv.slice(2);
const input = fs.readFileSync(0, 'utf8');
try {
  const limits = JSON.parse(input).rate_limits || {};
  const out = { at: Math.floor(Date.now() / 1000) };
  for (const name of ['five_hour', 'seven_day']) {
    const l = limits[name];
    if (l && Number.isFinite(l.used_percentage) && Number.isFinite(l.resets_at)) out[name] = { used_percentage: l.used_percentage, resets_at: Math.floor(l.resets_at) };
  }
  if (out.five_hour || out.seven_day) {
    // The installed copy keeps its data beside itself; it gets them too.
    const installed = path.join(process.env.LOCALAPPDATA || '', 'Programs', 'Browline', 'data');
    for (const dir of new Set([folder, installed].map((d) => path.resolve(d)))) {
      if (!fs.existsSync(dir)) continue;
      const file = path.join(dir, 'claude-usage.json'), made = `${file}.${process.pid}.tmp`;
      fs.writeFileSync(made, JSON.stringify(out));
      fs.renameSync(made, file);
    }
  }
} catch { /* a status line must never fail over this */ }
if (own) {
  const r = spawnSync(process.execPath, [own], { input, encoding: 'utf8', windowsHide: true });
  process.stdout.write(r.stdout || '');
  process.exitCode = r.status || 0;
}
