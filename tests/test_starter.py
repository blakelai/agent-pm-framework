"""Check the reusable distribution independently of generated project records."""
import re
import sys
import tempfile
import unittest
from pathlib import Path
from urllib.parse import unquote, urlsplit

ROOT = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(ROOT/'tests/legacy'))
from pmkit import governance, okf, planning, quality, settings
from pmkit.vault import read_note, resolve_link, save_note
from support import copy_starter


class StarterTests(unittest.TestCase):
    def setUp(self):
        self.temp = tempfile.TemporaryDirectory(prefix='pm-starter-')
        self.root = (Path(self.temp.name)/'vault').resolve()
        copy_starter(self.root)

    def tearDown(self):
        self.temp.cleanup()

    def test_template_placeholders_do_not_supply_missing_facts(self):
        for path in (self.root / '80_Templates').glob('*.md'):
            with self.subTest(template=path.name):
                fields, _ = read_note(path)
                self.assertNotIn('TBD', fields.values())
                for key in ('owner', 'baseline_id', 'baseline_sha256', 'result',
                            'decided_at', 'executed_at', 'measured_at', 'released_at'):
                    if key in fields:
                        self.assertIsNone(fields[key], key)

    def test_starter_has_no_demo_records(self):
        for folder in ['01_Sources/Assets','01_Sources/Extracted','01_Sources/Notes',
                       '01_Sources/Evidence','03_Systems/Repositories','03_Systems/Analysis',
                       '03_Systems/Snapshots','04_Requirements','05_Backlog','07_Decisions',
                       '08_Verification/Cases','90_Agent/Runs','90_Agent/Reports',
                       '00_Governance/Baselines']:
            self.assertEqual([p for p in (self.root/folder).rglob('*')
                              if p.is_file() and p.name!='.gitkeep'], [], folder)
        self.assertFalse((self.root/'samples').exists())
        self.assertFalse((self.root/'06_Delivery/Plan-Report.md').exists())

    def test_framework_names_and_prose_are_english(self):
        for p in self.root.rglob('*'):
            self.assertTrue(p.relative_to(self.root).as_posix().isascii(), str(p))
            if p.relative_to(self.root).as_posix() in okf.PROMPT_FILES:
                continue
            if p.suffix in {'.md','.canvas'}:
                self.assertIsNone(re.search(r'[\u3400-\u9fff]',p.read_text()),str(p))
            if (p.suffix=='.md' and p.name not in {'SKILL.md','index.md','log.md'}
                    and p.relative_to(self.root).as_posix() != 'agent/AGENTS.md'):
                self.assertEqual(read_note(p)[0].get('language'),'en',str(p))
        self.assertEqual(settings.load(self.root)['document_language'],'en')

    def test_project_language_does_not_change_framework_language(self):
        settings.update(self.root,'zh-TW')
        for path in ['README.md','HOME.md','00_Governance/Project-Setup.md',
                     '90_Agent/Working-with-Agents.md','.agents/skills/pm-prd/SKILL.md',
                     '80_Templates/BRD.md','03_Systems/OpenWiki-Integration.md']:
            self.assertEqual(settings.required_language(self.root,path),'en',path)
        self.assertEqual(settings.required_language(self.root,'04_Requirements/BRD/BRD-NEW.md'),'zh-TW')

    def test_fresh_validation_reports_setup_without_structural_errors(self):
        findings=quality.inspect(self.root)
        self.assertEqual([f for f in findings if f['level']=='ERROR'],[])
        self.assertEqual({f['code'] for f in findings},{'PROJECT_SETUP'})
        _,failures=quality.write_report(self.root,strict=True)
        self.assertGreater(failures,0)

    def test_unconfigured_planning_is_blocked_not_zero(self):
        with self.assertRaisesRegex(ValueError,'not configured'):
            planning.write_plan(self.root)
        meta,body=read_note(self.root/'06_Delivery/Plan-Report.md')
        self.assertEqual(meta['workflow_status'],'blocked')
        self.assertNotIn('Scheduled remaining effort',body)

    def test_periods_require_an_explicit_forecast_date(self):
        p=self.root/'06_Delivery/Iterations.md';m,b=read_note(p)
        save_note(p,m,'# Iterations\n\n| Sprint | Start | End | Goal |\n|---|---|---|---|\n| 1 | 2030-01-01 | 2030-01-07 | Test |')
        with self.assertRaisesRegex(ValueError,'set as_of'):
            planning.calculate(self.root)

    def test_status_accepts_empty_project_without_fabricating_date(self):
        _,body=read_note(governance.status_report(self.root))
        self.assertIn('not configured',body)
        self.assertIn('No backlog items recorded.',body)
        self.assertNotIn('[[06_Delivery/Plan-Report]]',body)

    def test_document_and_canvas_links_resolve(self):
        # Check PRD links from the location where an author instantiates the template.
        prd = self.root / '04_Requirements/PRD/PRD-TEST.md'
        prd.parent.mkdir(parents=True, exist_ok=True)
        meta, body = read_note(self.root / '80_Templates/PRD.md')
        save_note(prd, dict(meta, id='PRD-TEST'), body)
        for p in self.root.rglob('*'):
            if p.suffix not in {'.md','.canvas'}: continue
            if p.relative_to(self.root).as_posix() in okf.PROMPT_FILES:
                continue
            body=re.sub(r'```.*?```|~~~.*?~~~','',p.read_text(),flags=re.S)
            for target in re.findall(r'\[\[([^\]]+)\]\]',body):
                with self.subTest(file=p.relative_to(self.root),target=target):
                    self.assertTrue(resolve_link(self.root,target).is_file())
            if p.suffix=='.canvas': continue
            for target in re.findall(r'(?<!!)\[[^\]]+\]\(([^)]+)\)',body):
                target=unquote(target)
                if urlsplit(target).scheme or target.startswith('#'): continue
                with self.subTest(file=p.relative_to(self.root),target=target):
                    self.assertTrue((p.parent/target.split('#')[0]).is_file())

    def test_clean_okf_export_conforms_without_project_examples(self):
        target=Path(self.temp.name)/'bundle'
        result=okf.export(self.root,target)
        self.assertTrue(result['conformant'])
        self.assertFalse((target/'samples').exists())
        for prompt in okf.PROMPT_FILES:
            self.assertFalse((target/prompt).exists())
            self.assertEqual((target/(prompt+'.txt')).read_bytes(), (self.root/prompt).read_bytes())
        skills = target/'90_Agent/Skills'
        self.assertEqual(len(list(skills.glob('*.md'))), 10)
        self.assertTrue((skills/'pm-agent-tools.md').is_file())
        for p in target.rglob('*.md'):
            body=re.sub(r'```.*?```','',p.read_text(),flags=re.S)
            self.assertNotIn('[[',body,str(p))

    def test_okf_export_excludes_private_agent_state_and_build_files(self):
        for path in ['.pm-agent/runtime.sqlite3', '.pm-agent/config.toml',
                     'agent/target/build/private.txt', '.venv/private.txt', '.env']:
            p=self.root/path;p.parent.mkdir(parents=True,exist_ok=True);p.write_text('private test data')
        result=okf.export(self.root,Path(self.temp.name)/'bundle')
        self.assertTrue(result['conformant'])
        for name in ['.pm-agent', 'agent/target', '.venv', '.env']:
            self.assertFalse((Path(self.temp.name)/'bundle'/name).exists())


if __name__=='__main__': unittest.main()
