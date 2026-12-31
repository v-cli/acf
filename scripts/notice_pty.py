"""Linux real-terminal smoke. Isolated OS user data and project. Never alter real user consent."""
import argparse
from concurrent.futures import ThreadPoolExecutor
import errno
import json
import os
from pathlib import Path
import pty
import sqlite3
import statistics
import subprocess
import tempfile
import time


def terminal(cmd, project, env, pipe=False):
    out, out_tty = pty.openpty()
    err, err_tty = pty.openpty()
    try:
        result = subprocess.run(cmd, env=env, cwd=project, stdin=out_tty,
                                stdout=subprocess.PIPE if pipe else out_tty, stderr=err_tty, timeout=5)
        assert result.returncode == 0, cmd
    finally:
        os.close(out_tty); os.close(err_tty)
    def drain(fd):
        data = bytearray()
        with os.fdopen(fd, 'rb', buffering=0) as f:
            while True:
                try:
                    block = f.read(8192)
                except OSError as e:
                    if e.errno == errno.EIO: break
                    raise
                if not block: break
                data.extend(block)
        return bytes(data)
    stdout, stderr = drain(out), drain(err)
    return result.stdout if pipe else stdout, stderr


def main():
    p=argparse.ArgumentParser()
    p.add_argument('binary',type=Path)
    p.add_argument('--offline-netns',action='store_true',help='also test a cold refresh; use an isolated network namespace')
    args=p.parse_args(); acf=args.binary.resolve()
    with tempfile.TemporaryDirectory() as tmp:
        home=Path(tmp); acf_home=home/'.acf'; project=home/'project'; project.mkdir()
        env=dict(HOME=tmp,XDG_DATA_HOME=str(home/'xdg-data'),XDG_CACHE_HOME=str(home/'xdg-cache'),PATH='/usr/bin:/bin')
        db=acf_home/'data/release-notices/notices.sqlite'
        def run(*cmd,ok=True):
            proc=subprocess.run([acf,'--json',*cmd],env=env,cwd=project,capture_output=True,timeout=5)
            assert not proc.stderr and (proc.returncode==0)==ok, (cmd,proc)
            return json.loads(proc.stdout)
        assert run('update','--reminders','status')['data']['remindersEnabled'] is False
        assert run('update','--reminders','on',ok=False)['error']['code']=='approval_required'
        run('update','--reminders','off'); run('update','--online','--yes',ok=False)
        terminal([acf,'paths'],project,env)
        assert not acf_home.exists(), 'default business commands, status and off must not initialize anything'
        version=run('version')['toolVersion']
        assert run('--project',tmp,'update','--reminders','on','--yes',ok=False)['error']['code']=='invalid_root'
        assert not acf_home.exists()
        run('update','--reminders','on','--yes'); assert db.is_file()
        assert not (home/'xdg-data').exists()
        def query(sql, *params):
            c=sqlite3.connect(db); result=c.execute(sql, params).fetchall(); c.commit(); c.close(); return result
        # A cached fixture exercises delivery only; receipt/tag attestation is covered separately.
        query('INSERT INTO releases(version,checked,latest) VALUES (?,?,?)',version,int(time.time()),'99.0.0')
        out,err=terminal([acf,'paths'],project,env)
        assert b'99.0.0' not in out and err.count(b'99.0.0')==1 and b'original installer' in err
        for cmd in [('capabilities',),('version',),('paths','--json'),('paths','--non-interactive'),('--help',),('--version',),('update','--help'),('update','--reminders','status')]:
            assert not terminal([acf,*cmd],project,env)[1], cmd
        for extra in [dict(CI='1'),dict(VCLI_NO_UPDATE_CHECK='1'),dict(ACF_DATA_HOME=str(home/'other'))]:
            assert not terminal([acf,'paths'],project,env|extra)[1]
        assert not terminal([acf,'paths'],project,env,pipe=True)[1]
        run('update','--reminders','off'); assert not terminal([acf,'paths'],project,env)[1]
        assert query('SELECT * FROM releases')==[]
        if args.offline_netns:
            run('update','--reminders','on','--yes'); durations=[]
            for _ in range(25):
                start=time.monotonic(); assert not terminal([acf,'paths'],project,env)[1]; durations.append(time.monotonic()-start)
            # Independent CLI processes, not several SQLite connections in one POSIX process.
            run('update','--reminders','off'); run('update','--reminders','on','--yes')
            query('CREATE TABLE reservations(n INTEGER)')
            for event in ['INSERT','UPDATE OF attempt']:
                query(f'CREATE TRIGGER audit_{event.split()[0]} AFTER {event} ON releases BEGIN INSERT INTO reservations VALUES (1); END')
            with ThreadPoolExecutor(max_workers=12) as pool:
                assert all(not e for _,e in pool.map(lambda _: terminal([acf,'paths'],project,env),range(24)))
            assert query('SELECT count(*) FROM reservations')==[(1,)]
            rows=query('SELECT attempt,checked,ticket FROM releases')
            assert len(rows)==1 and rows[0][0]>0 and rows[0][1]==0 and rows[0][2].startswith('working:'), rows
            print(f'offline 25 launches: cold={durations[0]*1000:.1f}ms median={statistics.median(durations)*1000:.1f}ms max={max(durations)*1000:.1f}ms')
        assert list(project.iterdir())==[]
        print('explicit consent, delivery on stderr only, suppression and revocation: OK')


if __name__=='__main__':
    main()
