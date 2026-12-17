// Run on the patched sources with the FlClash package configuration.
import 'package:fl_clash/common/release_asset.dart';
import 'package:fl_clash/common/release_version.dart';

void main() {
  ReleaseVersion? previous;
  for (final tag in ['v0.9.5', 'v0.9.5.1', 'v0.9.5.9', 'v0.9.5.10', 'v0.9.6']) {
    final version = ReleaseVersion.tryParse(tag);
    if (version == null ||
        version.toString() != tag ||
        (previous != null && !(version > previous))) {
      throw StateError('Invalid version ordering or display for $tag');
    }
    if (!namesReleaseFiles(tag) ||
        updateChecksumsName(tag) != 'FlClash-${tag.substring(1)}-SHA256SUMS') {
      throw StateError('Cannot resolve update assets for $tag');
    }
    previous = version;
  }
}
