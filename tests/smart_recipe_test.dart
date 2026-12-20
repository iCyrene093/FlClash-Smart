// Copy to test/common in a prepared FlClash checkout and set CONCORD_BIN.
import 'package:fl_clash/enum/enum.dart';
import 'package:fl_clash/models/models.dart';
import 'package:flutter_test/flutter_test.dart';

import '../helpers/core_compose.dart';

void main() {
  const source = {'allow-lan': true, 'mixed-port': 9876};
  composedTest(
    'fresh settings keep the LAN closed and inherit the port',
    () async {
      final config = await composedWithPatch(source);
      expect(config['allow-lan'], false);
      expect(config['mixed-port'], 9876);
      expect(
        defaultClashConfig.generalOverrideKeys,
        contains(GeneralOverrideKey.allowLan),
      );
    },
  );
  composedTest(
    'explicitly following a trusted profile keeps its LAN choice',
    () async {
      final config = await composedWithPatch(
        source,
        patchConfig: const PatchClashConfig(generalOverrideKeys: {}),
      );
      expect(config['allow-lan'], true);
    },
  );
  composedTest(
    'profile updater and keep-alive settings survive by default',
    () async {
      const profile = {
        'geo-auto-update': false,
        'geo-update-interval': 6,
        'keep-alive-idle': 25,
        'disable-keep-alive': false,
      };
      final config = await composedWithPatch(profile);
      for (final entry in profile.entries) {
        expect(config[entry.key], entry.value, reason: entry.key);
      }
      final changed = await composedWithPatch(
        profile,
        patchConfig: const PatchClashConfig(
          generalOverrideKeys: {GeneralOverrideKey.disableKeepAlive},
          disableKeepAlive: true,
          keepAliveIdle: 17,
        ),
      );
      expect(changed['disable-keep-alive'], true);
      expect(changed['keep-alive-idle'], 17);
    },
  );
}
