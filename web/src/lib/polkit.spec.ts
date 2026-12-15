import { readFileSync } from 'node:fs';
import { runInNewContext } from 'node:vm';
import { describe, expect, it } from 'vitest';

// Runs packaging/polkit/50-mirian.rules with a minimal polkit stand-in.
const source = readFileSync(
	new URL('../../../packaging/polkit/50-mirian.rules', import.meta.url),
	'utf8'
);

type Rule = (
	action: { id: string; lookup: (key: string) => string },
	subject: { user: string }
) => string;

function loadRule(): Rule {
	const rules: Rule[] = [];
	const polkit = {
		Result: { YES: 'yes', NO: 'no', NOT_HANDLED: 'not_handled' },
		addRule: (rule: Rule) => rules.push(rule)
	};
	runInNewContext(source, { polkit });
	expect(rules).toHaveLength(1);
	return rules[0];
}

function decide(
	user: string,
	unit: string,
	verb: string,
	id = 'org.freedesktop.systemd1.manage-units'
) {
	const details: Record<string, string> = { unit, verb };
	return loadRule()({ id, lookup: (key) => details[key] }, { user });
}

describe('polkit rule', () => {
	it('lets the panel start, stop and restart the node services', () => {
		for (const unit of ['bitcoind.service', 'electrs.service']) {
			for (const verb of ['start', 'stop', 'restart']) {
				expect(decide('mirian', unit, verb)).toBe('yes');
			}
		}
	});

	it('does not grant anything else', () => {
		expect(decide('mirian', 'sshd.service', 'stop')).toBe('not_handled');
		expect(decide('mirian', 'bitcoind.service', 'enable')).toBe('not_handled');
		expect(decide('mirian', 'bitcoind.service', 'reload-or-restart')).toBe('not_handled');
		expect(decide('alice', 'bitcoind.service', 'stop')).toBe('not_handled');
		expect(
			decide('mirian', 'bitcoind.service', 'stop', 'org.freedesktop.systemd1.manage-unit-files')
		).toBe('not_handled');
	});
});
