"""CW quality decisions based on the 19–20 December 2026 9A replay."""
import asyncio
import json
from pathlib import Path
import time
import unittest

from spot_processing import SpotProcessor
from test_relay import relay_module, definitions, Writer
from test_spot_processing import START, gc, line


class ContestTests(unittest.TestCase):
    def setUp(self):
        self.now = 1797746880  # 06:08 UTC
        self.engine = SpotProcessor(clock=lambda: self.now)

    def send(self, call, rx, freq=7030, source='rbn', stamp=None, **options):
        stamp = stamp or time.strftime('%H%MZ', time.gmtime(self.now))
        wire = f'DX de {rx}-#: {freq} {call} CW 18 dB 35 WPM CQ {stamp}'.encode()
        return self.engine.process(source, 'rbn', wire, **options)

    def run_on(self, call, n, freq=7030):
        for i in range(n):
            self.send(call, f'DL{i}A', freq)

    def test_tk0c_pair_against_live_es9c(self):
        self.run_on('ES9C', 58)
        self.now += 7
        self.assertFalse(self.send('TK0C', 'EA8/DF4UE', 7030.1))
        self.now += 21
        self.send('ES9C', 'G4ZFE')
        self.now += 4
        self.assertFalse(self.send('TK0C', 'GM0UDL'))
        decision = self.engine.last_evaluation
        self.assertEqual((decision['occupant'], decision['occupant_support']), ('ES9C', 59))
        self.assertEqual((decision['support'], decision['required']), (2, 5))
        self.assertNotIn(('40M', 'CW', 'TK0C'), self.engine.repeats)

    def test_busy_contest_cannot_evict_cw_with_general_cache(self):
        self.engine = SpotProcessor({'max_entries': 3, 'cw_max_entries': 12}, clock=lambda: self.now)
        self.run_on('ES9C', 5, 3538)
        self.run_on('W1AW', 5, 21020)
        self.assertFalse(self.send('TK0C', 'MM0ZBH', 3538.1))
        self.assertFalse(self.send('TK0C', 'ON6URE-1', 3537.9))
        self.assertEqual(self.engine.last_evaluation['occupant'], 'ES9C')
        self.assertEqual(len(self.engine.measurements), 3)
        self.run_on('JA1ABC', 12, 14020)
        self.assertEqual(len(self.engine.cw_reports), 12)
        self.assertTrue(all(obs.spot.call == 'JA1ABC' for obs in self.engine.cw_reports.values()))

    def test_s53r_takes_over_then_s53m_returns(self):
        for contest in (False, True):
            self.engine = SpotProcessor({'contest_cw': contest}, clock=lambda: self.now)
            self.run_on('S53M', 14, 14012)
            self.now += 80
            self.assertFalse(self.send('S53R', 'RK3TD-2', 14012.1))
            self.now += 1
            self.assertIn(b' S53R ', self.send('S53R', 'CT1EYQ', 14012)[0])
            self.run_on('S53R', 40, 14012)
            self.now += 105
            self.assertFalse(self.send('S53M', 'G4ZFE', 14012))
            self.assertIn(b' S53M ', self.send('S53M', 'W1NT', 14012)[0])

    def test_caller_needs_more_support_during_a_live_run(self):
        for receivers, required in ((4, 2), (5, 3), (15, 3), (16, 4), (30, 4), (31, 5)):
            self.engine = SpotProcessor(clock=lambda: self.now)
            self.run_on('S53M', receivers, 14013)
            for i in range(required - 1):
                self.assertFalse(self.send('F6DCQ', f'K{i}A', 14013))
            self.assertEqual(self.engine.last_evaluation['required'], required)
            self.assertFalse(self.send('F6DCQ', 'K0A-2', 14013, source='mirror'))
            self.assertTrue(self.send('F6DCQ', 'W1NT', 14013))

    def test_delayed_wire_copy_cannot_wake_a_quiet_runner(self):
        self.run_on('S53M', 16)
        self.now += 125
        self.send('S53M', 'W1NT', stamp='0608Z')
        self.assertFalse(self.send('S53R', 'CT1EYQ'))
        self.assertTrue(self.send('S53R', 'G4ZFE'))

    def test_no_pooling_unrelated_calls_or_opposite_edges(self):
        self.run_on('S53M', 3, 7029.9)
        self.run_on('S53R', 3, 7030.1)
        for i in range(3):
            self.send('S53M', f'G{i}B', 7030.1)
        self.assertFalse(self.send('F6DCQ', 'G4ZFE'))
        self.assertEqual(self.engine.last_evaluation['occupant_support'], 3)
        self.assertTrue(self.send('F6DCQ', 'W1NT'))

    def test_clear_frequency_weak_run_and_history(self):
        self.assertFalse(self.send('JA1ABC', 'K1A'))
        self.assertFalse(self.send('JA1ABC', 'K1A-2', source='mirror'))
        self.assertTrue(self.send('JA1ABC', 'K2B', history=True))
        self.assertFalse(self.send('JA1ABC', 'K1A'))
        self.assertEqual(self.engine.last_evaluation['reason'], 'cw-awaiting-confirmation')
        self.now += 89
        self.assertFalse(self.send('JA1ABC', 'K1A'))
        self.now += 1
        self.assertTrue(self.send('JA1ABC', 'K1A', 7030.1))

    def test_history_does_not_survive_reset_or_expiry(self):
        self.assertFalse(self.send('JA1ABC', 'K1A'))
        self.engine.reset_source('rbn')
        self.now += 100
        self.assertFalse(self.send('JA1ABC', 'K1A'))
        self.now += 900
        self.engine.snapshot()
        self.assertFalse(self.engine.cw_history)

    def test_contest_discovery_limits_and_unknown_time(self):
        self.assertFalse(self.send('JA1ABC', 'K1A', stamp='undated'))
        self.assertFalse(self.send('JA1ABC', 'K2B'))
        self.assertFalse(self.send('JA1ABC', 'K3C', 7030.301))
        self.now += 120
        self.assertFalse(self.send('JA1ABC', 'K4D', 7030.15))
        self.assertTrue(self.send('JA1ABC', 'K5E', 7030.45))

    def test_hopper_can_settle_and_qualify_with_one_receiver(self):
        for freq in (7010, 7020, 7030, 7040):
            self.assertFalse(self.send('JA1ABC', 'K1A', freq))
            self.now += 10
        self.assertEqual(self.engine.last_evaluation['reason'], 'cw-hopping')
        self.now += 100
        self.assertTrue(self.send('JA1ABC', 'K1A', 7040))

    def test_default_and_shipped_profiles(self):
        self.assertTrue(self.engine.config['contest_cw'])
        for name in ('spot-collector.json', 'spot-collector.test.json'):
            config = json.loads((Path(__file__).resolve().parents[1] / name).read_text())
            self.assertTrue(SpotProcessor(config['spot_processing']).config['contest_cw'])
        for config in ({'contest_cw': 'false'}, {'contest_cw': 1},
                       {'cw_max_entries': 1.5}, {'cw_max_entries': 0}):
            with self.assertRaises(ValueError):
                SpotProcessor(config)

    def test_hopper_and_return_within_one_minute(self):
        for freq in (7010, 7020, 7030, 7040):
            self.assertFalse(self.send('JA1ABC', 'K1A', freq))
            self.now += 10
        self.assertEqual(self.engine.last_evaluation['reason'], 'cw-hopping')
        self.assertFalse(self.send('JA1ABC', 'K2B', 7040))
        self.assertFalse(self.send('JA1ABC', 'K1A', 7010))
        self.assertTrue(self.send('JA1ABC', 'K2B', 7010))

    def test_competing_run_does_not_consume_a_move(self):
        self.run_on('JA1ABC', 2, 7010)
        anchor = self.engine.repeats['40M', 'CW', 'JA1ABC']
        self.run_on('S53M', 5)
        self.now += 1
        self.assertFalse(self.send('JA1ABC', 'K1A'))
        self.assertFalse(self.send('JA1ABC', 'K2B'))
        self.assertEqual(self.engine.last_evaluation['reason'], 'cw-conflict-unconfirmed')
        self.assertEqual((anchor.frequency, anchor.changes), (7010000, 0))
        self.assertTrue(self.send('JA1ABC', 'K3C'))
        self.assertEqual((anchor.frequency, anchor.changes), (7030000, 1))

    def test_opaque_upstream_tags_are_not_receivers(self):
        self.engine.clock = lambda: START
        self.assertFalse(self.engine.process('go', 'gocluster', gc(origin='DL1AAA-1-#')))
        mirror = line(origin='DL1AAA-2-#', extra=b'CQ Q:9')
        self.assertFalse(self.engine.process('primary', 'cluster', mirror))
        distinct = line(origin='DL2BBB-#', extra=b'CQ Q:3')
        self.assertEqual(self.engine.process('primary', 'cluster', distinct), [distinct])

    def test_people_modes_and_opt_out(self):
        human = line(origin='K3A', report='', extra=b'heard on CW')
        digital = line(mode='FT8')
        for packet in (human, digital):
            self.assertEqual(self.engine.process('cluster', 'cluster', packet, history=True), [packet])
        engine = SpotProcessor(clock=lambda: START)
        for packet in (human, digital):
            self.assertEqual(engine.process('cluster', 'cluster', packet), [packet])
        self.assertFalse(engine.cw_history)
        self.engine.config['contest_cw'] = False
        self.assertTrue(self.send('JA1ABC', 'K1A'))


class RelayContestTests(unittest.IsolatedAsyncioTestCase):
    async def test_default_relay_holds_until_independent_receiver_and_reports_it(self):
        relay = relay_module.TelnetRelay(definitions(), {}, 0, 'TK0C-9', 'login: ')
        relay.processor.clock = lambda: START
        client = Writer()
        relay.client_writers.append(client)
        queue = relay.client_queues[client] = asyncio.Queue(10)
        await relay._process_rbn_data('primary', line(origin='K1A-#') + b'\r\n')
        self.assertTrue(queue.empty())
        self.assertEqual(relay.source_spot_counts['primary']['held'], 1)
        self.assertIn('Contest CW filter: on | Reports held: 1', relay._build_status_message(long=True))
        second = gc(origin='DL2AAA-#') + b'\r\n'
        await relay._process_rbn_data('go', second + second)
        self.assertEqual(queue.get_nowait(), second)
        self.assertTrue(queue.empty())
