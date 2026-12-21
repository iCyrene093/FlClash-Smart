// Copy to test/common in a prepared FlClash checkout and set CONCORD_BIN.
import 'package:fl_clash/core/core.dart' show GeneralSettings;
import 'package:fl_clash/enum/enum.dart';
import 'package:fl_clash/features/editor/clash_schema.dart';
import 'package:fl_clash/models/models.dart';
import 'package:fl_clash/providers/action.dart';
import 'package:fl_clash/providers/config.dart';
import 'package:fl_clash/providers/database.dart';
import 'package:fl_clash/providers/state.dart';
import 'package:fl_clash/state.dart';
import 'package:flutter_test/flutter_test.dart';
import 'package:riverpod/riverpod.dart';

import '../helpers/core_compose.dart';
import '../helpers/test_profiles.dart';

void main() {
  test(
    'controller changes update inherited ports without saving an override',
    () {
      final container = ProviderContainer(
        overrides: [profilesProvider.overrideWith(TestProfiles.new)],
      );
      addTearDown(container.dispose);
      final saved = globalState.runningMixedPort.value;
      addTearDown(() => globalState.runningMixedPort.value = saved);
      globalState.runningMixedPort.value = 9876;
      container
          .read(networkSettingProvider.notifier)
          .update((s) => s.copyWith(systemProxy: true));
      final general = container.read(coreGeneralActionProvider.notifier);
      void change(int mixed, int? http) {
        general.adopt(
          GeneralSettings.fromJson({
            'mode': 'rule',
            'logLevel': 'error',
            'allowLan': false,
            'ipv6': false,
            'mixedPort': mixed,
            'port': ?http,
            'tcpConcurrent': true,
            'findProcessMode': 'strict',
          }),
        );
        expect(container.read(patchClashConfigProvider).mixedPort, 0);
      }

      expect(container.read(proxyStateProvider).port, 9876);
      change(8888, 8118);
      expect(container.read(proxyStateProvider).port, 8888);
      change(0, 8118);
      expect(container.read(proxyStateProvider).port, 8118);
      change(0, null);
      expect(container.read(proxyStateProvider).port, 8118);
      change(0, 0);
      expect(container.read(proxyStateProvider).systemProxy, isFalse);
      change(9889, 0);
      expect(container.read(proxyStateProvider).systemProxy, isTrue);
      expect(container.read(proxyStateProvider).port, 9889);
    },
  );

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
