-- Slice of Live's Live-plugins-1.db: only what plugin_info.py reads.
CREATE TABLE plugin_modules (module_id INTEGER PRIMARY KEY, path TEXT);
CREATE TABLE plugins (plugin_id INTEGER PRIMARY KEY, module_id INTEGER, dev_identifier TEXT, name TEXT, enabled INTEGER);
INSERT INTO plugin_modules VALUES (1, '/data/.vst3/Good.vst3'), (2, '/data/.vst3/Off.vst3'), (3, '/data/.vst3/Bad.vst3');
INSERT INTO plugins VALUES (1, 1, 'VST3-ABCDEF01-9182-FAEB-566D-624153675854', 'Good', 1);
INSERT INTO plugins VALUES (2, 2, 'VST3-11111111-2222-3333-4444-555555555555', 'Off', 0);
INSERT INTO plugins VALUES (3, 3, 'VST3-nothex', 'Bad', 1);
