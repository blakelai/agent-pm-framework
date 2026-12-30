"""Legacy fixture 2 only. Verify a fixed selected BRD → PLAN diagnostic from final native chat --json turns."""
import hashlib
import json
from pathlib import Path
import sqlite3
import sys


def fingerprint(data):
    return hashlib.sha256(data).hexdigest()


def check(vault, preview, saved, resumed, final):
    sid = final['session_id']
    task = sid + ':chat:0'
    for event in (preview, saved, resumed, final):
        assert event['session_id'] == sid and event['type'] == 'turn.finished'
    assert preview['task']['parent_id'] == saved['task']['parent_id'] == task
    assert preview['task']['id'] == saved['task']['id']
    assert saved['continuation']['decision_draft']['state'] == 'adopted'
    assert resumed['task']['id'] == final['task']['id'] == task
    assert resumed['task']['workflow']['next'] == 'delivery_plan'
    assert final['task']['workflow']['verified'] == ['brd', 'delivery_plan']
    assert len(final['task']['artifacts']) == 2
    brd, plan = final['task']['artifacts']
    assert brd == saved['task']['artifacts'][0] == resumed['task']['artifacts'][0]
    assert brd['state'] == 'reflected' and plan['state'] == 'saved'
    assert brd['path'].startswith('04_Requirements/') and plan['path'].startswith('09_Operations/')
    db = sqlite3.connect((vault/'.pm-agent/runtime.sqlite3').as_uri()+'?mode=ro', uri=True)
    session = json.loads(db.execute('SELECT payload FROM sessions WHERE id=?', (sid,)).fetchone()[0])
    assert session['id'] == sid and session['stage'] == 'workflow' and session['chat_objective'] == 0
    prompt = session['history'][0]['content'].split('\n\n[Application source locator:')[0]
    card = Path(__file__).resolve().parents[1]/'participant/greenfield/START.md'
    assert prompt.rstrip() == card.read_text().rstrip()
    positions = {key:int(i) for i, calls in session['tool_executions'].items() for key in calls.values()}
    assert positions[brd['execution_id']] < positions[plan['execution_id']]
    selected, = session['past_decision_drafts']
    assert selected['workflow'] == 0 and selected['target'] == brd['path'] and selected['action'] == 'create'
    assert selected['history_range']['start'] <= positions[brd['execution_id']] < selected['history_range']['end']
    assert positions[plan['execution_id']] >= selected['history_range']['end']
    receipt, = [r for r in final['clarification_receipts'] if r['question'] == selected['question']]
    assert receipt['state'] == 'published'
    for field in ('question', 'answer_path'):
        key = 'question_sha256' if field == 'question' else 'answer_sha256'
        assert receipt[key] == selected[key] == fingerprint((vault/receipt[field]).read_bytes())
    adoption, = [a for a in receipt['adoption'] if a['path'] == brd['path']]
    assert adoption['state'] == 'reflected' and adoption['sha256'] == brd['sha256']
    for artifact in (brd, plan):
        path, execution = artifact['path'], artifact['execution_id']
        file = (vault/path).resolve()
        assert vault in file.parents and fingerprint(file.read_bytes()) == artifact['sha256']
        rows = db.execute("""SELECT arguments, result FROM ledger
            WHERE session=? AND call_id=? AND name='write_draft' AND status='completed'""", (sid, execution))
        (args, result), = rows
        args, result = json.loads(args), json.loads(result)
        assert args['path'] == path and args['expected_hash'] is None
        assert result['status'] == 'draft_saved' and result['sha256'] == artifact['sha256']
        review, = [r for r in session['draft_reviews'] if r.get('execution_id') == execution and r['outcome']=='supported']
        assert review['state']=='completed' and review['packet']['path']==path
        assert review['packet_sha256'] == result['grounding_review']['packet_sha256']
        assert review['candidate_sha256'] == artifact['sha256'] == fingerprint(review['packet']['candidate'].encode())
        if artifact is brd:
            confirmation = result['applied_preview']
            assert confirmation['id'] == preview['pending']['preview_id'] and confirmation['confirmed_at']
            assert confirmation['path'] == path and adoption['review']['packet_sha256'] == review['packet_sha256']
    db.close()
    return dict(execution_kind='fixed', task_id=task, saves=[brd, plan], semantic_outcome='not_run')


if __name__ == '__main__':
    if not __debug__:
        raise SystemExit('Enable Python assertions')
    print(json.dumps(check(Path(sys.argv[1]).resolve(), *[
        json.loads(Path(file).read_text().splitlines()[-1]) for file in sys.argv[2:]])))
