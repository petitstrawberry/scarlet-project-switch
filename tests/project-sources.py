#!/usr/bin/env python3
"""Check that the Switch images are Nix values over one Scarlet revision."""
import hashlib
import json
from pathlib import Path
import re
import shutil
import subprocess
import sys
import tempfile
import tomllib
import unittest

ROOT = Path(__file__).resolve().parents[1]
PROJECT = ROOT / 'projects/aarch64-switch-l4t'
SCARLET = 'https://github.com/petitstrawberry/Scarlet'


def evaluate_images(path):
    """images.nix's layers, with each bundle replaced by a marker naming it."""
    text = path.read_text()
    names = {kind: sorted(set(re.findall(rf's\.{kind}\.([A-Za-z0-9-]+)', text)))
             for kind in ('scarlet', 'bundles', 'packages')}
    def markers(kind, value):
        return ' '.join(f'"{name}" = {value(name)};' for name in names[kind])
    expression = f'''
      let s = {{
        scarlet = {{ {markers('scarlet', lambda n: f'[ {{ scarlet = "{n}"; }} ]')} }};
        bundles = {{ {markers('bundles', lambda n: f'[ {{ bundle = "{n}"; }} ]')} }};
        packages = {{ {markers('packages', lambda n: f'"/packages/{n}"')} }};
        here = "/here";
        root = "/root";
      }};
      in import {path} s
    '''
    result = subprocess.run(['nix-instantiate', '--eval', '--strict', '--json', '--expr', expression],
                            check=True, capture_output=True, text=True)
    return json.loads(result.stdout)


def flatten(layers):
    for layer in layers:
        if isinstance(layer, list):
            yield from flatten(layer)
        else:
            yield layer


class SourceTests(unittest.TestCase):
    def test_images_are_described_only_in_nix(self):
        manifest = tomllib.loads((PROJECT / 'scarlet.toml').read_text())
        self.assertEqual(set(manifest), {'schema_version', 'project', 'userspace', 'bsp', 'modules'})
        self.assertFalse((PROJECT / 'scarlet.lock').exists())
        self.assertEqual(sorted((PROJECT / 'bundles').glob('*.toml')), [])
        self.assertFalse((PROJECT / 'tools/package-l4t.sh').exists())
        self.assertFalse((ROOT / 'scripts/build-console.sh').exists())
        probe = tomllib.loads((ROOT / 'tests/boot-probe/scarlet.toml').read_text())
        self.assertEqual(set(probe), {'schema_version', 'project', 'bsp', 'modules'})
        self.assertFalse((ROOT / 'tests/boot-probe/scarlet.lock').exists())

    def test_kernel_and_bundles_come_from_the_scarlet_input(self):
        source = tomllib.loads((PROJECT / 'scarlet.toml').read_text())['bsp']['kernel']['source']
        self.assertEqual(source['git'], SCARLET)
        self.assertRegex(source['rev'], r'^[0-9a-f]{40}$')
        lock = json.loads((ROOT / 'flake.lock').read_text())
        scarlet = lock['nodes'][lock['nodes']['root']['inputs']['scarlet']]['locked']
        self.assertEqual((scarlet['owner'], scarlet['repo']), ('petitstrawberry', 'Scarlet'))
        self.assertEqual(scarlet['rev'], source['rev'])
        probe = tomllib.loads((ROOT / 'tests/boot-probe/scarlet.toml').read_text())
        self.assertEqual(probe['bsp']['kernel']['source'], source)
        # nix/packages.nix refuses a kernel whose revision is not the input's.
        self.assertIn('kernelRev == scarlet.rev', (ROOT / 'nix/packages.nix').read_text())
        self.assertNotIn('Scarlet/kernel', (PROJECT / 'bsp/Cargo.toml').read_text())

    def test_images_layer_the_upstream_and_firmware_bundles(self):
        images = evaluate_images(PROJECT / 'images.nix')
        for image, bundles in [('initramfs', {'base', 'cli-utils', 'wireless', 'bluetooth'}),
                               ('rootfs', {'full'})]:
            layers = list(flatten(images[image]['layers']))
            self.assertEqual(layers[0], {'bundle': 'sgfx-maxwell'})
            self.assertEqual({layer['scarlet'] for layer in layers if 'scarlet' in layer}, bundles)
            local = {layer['bundle'] for layer in layers if 'bundle' in layer}
            for bundle in ('wifi-firmware', 'bluetooth-firmware', 'gpu-firmware', 'usb-firmware-license'):
                self.assertIn(bundle, local)
        rootfs = {layer['bundle'] for layer in flatten(images['rootfs']['layers']) if 'bundle' in layer}
        self.assertIn('nvdec-player', rootfs)

    def test_boot_probe_initramfs_is_the_loader_and_switch_init(self):
        images = evaluate_images(ROOT / 'tests/boot-probe/images.nix')
        layers = list(flatten(images['initramfs']['layers']))
        # The marker base bundle has no /bin/scarlet-ld layer, so only /init
        # remains; the real bundle contributes the loader.
        self.assertEqual(layers, [{'kind': 'copy', 'source': '/packages/switchInit/bin/switch-init', 'to': '/init'}])
        self.assertIn('"/bin/scarlet-ld"', (ROOT / 'tests/boot-probe/images.nix').read_text())

    def test_bluetooth_patch_import_rejects_corruption(self):
        # Run the real importer with disposable source data, so CI exercises
        # its checks without distributing the radio patch.
        pins = json.loads((PROJECT / 'bluetooth-firmware.json').read_text())
        name, = pins['files']
        self.assertEqual(name, 'BCM4356A3.hcd')
        data = b'fixture patch'
        pins['files'][name] = {'size': len(data), 'sha256': hashlib.sha256(data).hexdigest()}
        with tempfile.TemporaryDirectory() as directory:
            root = Path(directory)
            scripts = root / 'scripts'
            scripts.mkdir()
            importer = scripts / 'import-wifi-firmware.py'
            shutil.copy2(ROOT / 'scripts' / importer.name, importer)
            project = root / PROJECT.relative_to(ROOT)
            project.mkdir(parents=True)
            (project / 'bluetooth-firmware.json').write_text(json.dumps(pins))
            source = root / 'extracted'
            source.mkdir()
            source_file = source / name
            source_file.write_bytes(data)
            run_import = [sys.executable, str(importer), '--radio', 'bluetooth', '--directory', str(source)]
            subprocess.run(run_import, check=True, capture_output=True)
            imported = project / 'firmware/bluetooth' / name
            self.assertEqual(imported.read_bytes(), data)
            source_file.write_bytes(bytes(len(data)))
            bad = subprocess.run(run_import, capture_output=True)
            self.assertNotEqual(bad.returncode, 0)
            self.assertIn(b'mismatched firmware', bad.stderr)
            self.assertEqual(imported.read_bytes(), data)

    def test_video_player_keeps_only_the_tegra_decoders(self):
        packages = (ROOT / 'nix/packages.nix').read_text()
        player = packages[packages.index('  videoPlayer ='):packages.index('  swvctl =')]
        self.assertIn('src = scarlet;', player)
        self.assertIn('defaultFeatures = false;', player)
        features = player[player.index('features = ['):]
        self.assertEqual(re.findall(r'"([a-z0-9-]+)"', features[:features.index('];')]),
                         ['h264-stateless-hw', 'mp4-aac'])

    def test_driver_and_userspace_scarlet_dependencies_share_the_kernel_revision(self):
        manifest = tomllib.loads((PROJECT / 'scarlet.toml').read_text())
        source = manifest['bsp']['kernel']['source']
        checked = 0
        for directory in ('drivers', 'userspace', 'tests'):
            for path in (ROOT / directory).rglob('Cargo.toml'):
                if any(part in ('target', '.scarlet') for part in path.parts):
                    continue
                for line in path.read_text().splitlines():
                    if source['git'] in line:
                        self.assertIn(source['rev'], line, str(path))
                        checked += 1
        self.assertGreater(checked, 20)


if __name__ == '__main__':
    unittest.main()
