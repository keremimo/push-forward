-- Slice of Live's Live-plugins-1.db: only what plugin_info.py reads.
CREATE TABLE plugin_modules (module_id INTEGER PRIMARY KEY, path TEXT);
CREATE TABLE plugins (plugin_id INTEGER PRIMARY KEY, module_id INTEGER, dev_identifier TEXT, name TEXT, vendor TEXT, enabled INTEGER);
INSERT INTO plugin_modules VALUES (1, '/data/.vst3/Good.vst3'), (2, '/data/.vst3/Off.vst3'), (3, '/data/.vst3/Bad.vst3'), (4, '/data/.vst3/Fx.vst3');
INSERT INTO plugins VALUES (1, 1, 'device:vst3:instr:abcdef01-9182-faeb-566d-624153675854?n=Surge%20XT', 'Good', 'Acme, LLC', 1);
INSERT INTO plugins VALUES (2, 2, 'device:vst3:instr:11111111-2222-3333-4444-555555555555?n=Off', 'Off', '', 0);
INSERT INTO plugins VALUES (3, 3, 'device:vst3:instr:nothex', 'Bad', '', 1);
INSERT INTO plugins VALUES (4, 4, 'device:vst3:audiofx:0a0b0c0d-0e0f-1011-1213-141516171819?n=Fx', NULL, NULL, 1);
