// Copy to test/common in a prepared FlClash checkout and set CONCORD_BIN.
import 'package:fl_clash/enum/enum.dart';
import 'package:fl_clash/features/editor/clash_schema.dart';
import 'package:fl_clash/models/models.dart';
import 'package:flutter_test/flutter_test.dart';

import '../helpers/core_compose.dart';

void main() {
  test('the editor offers Smart keys in their own sections', () {
    final top = clashConfigSchema.fields;
    expect(
      top.keys,
      containsAll(['lgbm-auto-update', 'lgbm-update-interval', 'lgbm-url']),
    );
    expect(top['profile']!.fields, contains('smart-collector-size'));
    final group = top['proxy-groups']!.entry!;
    for (final key in [
      'uselightgbm',
      'collectdata',
      'sample-rate',
      'prefer-asn',
    ]) {
      expect(group.variants['smart'], contains(key));
      expect(group.fields, isNot(contains(key)));
      expect(group.variants['url-test'], isNot(contains(key)));
    }
  });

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
