#!/usr/bin/python3 -B
"""Build the supplemental SM6225 modules against a named Ubuntu header set."""
import hashlib
import json
import os
from pathlib import Path
import re
import shutil
import subprocess as sp
import sys
import tarfile

EXPECTED = dict(item.split(':') for item in """
bluetooth:E619267A83C7FEB839812B6 hci_uart:9471C390F7939363C81767F
rpmb_core:593469A4E97BCAF43CE54BB ufshcd_core:B347196FCFD5B3CFDC63206 ufs_qcom:0998402EB2663428296534B
snd_soc_qcom_sdw:298BCE18D15757AE7BD8CC2 sm6225_adc_hwmon:3197C48E87530B9229F3B58
sm6225_cci_link:35845C01A3F67E25CF0E66B sm6225_geni_uart_pm:BDDB70E76D61D2C98A120EB
snd_q6apm:0658FC27DD9AA8337D959F6 soundwire_qcom:DD2DB2C4ADFE0D584F9EA6E
pinctrl_lpass_lpi:3602AC3D84F700903BDC88C pinctrl_sm6115_lpass_lpi:1A6EB13BE69FDFC4DBAC2A0
snd_soc_lpass_va_macro:CE6CF6D4CCB560F33420A80 snd_soc_lpass_rx_macro:10BABCB44B8D9B307FA72C6 snd_soc_lpass_tx_macro:1657ECEF51FD56E5AC4694B
""".split())
SOURCE = "1532b08509ee771e147b8ab573ad5a30db2ee474223a696338dea20bcf4aed3f"


def require(ok, reason):
    if not ok:
        raise RuntimeError(reason)


def run(*args):
    p = sp.run(args, stdout=sp.PIPE, stderr=sp.STDOUT, timeout=1200)
    if p.returncode:
        raise RuntimeError(str(args[0]) + ": " + p.stdout.decode(errors='replace')[-1400:])
    return p.stdout.decode().strip()


def sha(p):
    return hashlib.sha256(p.read_bytes()).hexdigest()


def compile_set(release, archive, work):
    headers = Path('/lib/modules') / release / 'build'
    require(re.fullmatch(r'[0-9]+\.[0-9]+\.[0-9]+-\d+-generic', release), 'unsupported ABI')
    require((headers/'include/config/kernel.release').read_text().strip() == release, 'wrong headers')
    require(sha(archive) == SOURCE, 'source mismatch')
    work.mkdir(mode=0o700)
    with tarfile.open(archive) as t:
        t.extractall(work, filter='data')
    lpass = work/'mods'
    lpass.mkdir()
    for directory in ('drivers/pinctrl/qcom','drivers/pinctrl','sound/soc/codecs'):
        for p in (work/directory).glob('*.[ch]'):
            shutil.copyfile(p, (work if directory == 'drivers/pinctrl' else lpass)/p.name)
    (lpass/'Kbuild').write_text((work/'drivers/pinctrl/qcom/Kbuild').read_text() +
                                (work/'sound/soc/codecs/Kbuild').read_text())
    (work/'Kbuild').write_text((work/'Kbuild').read_text().split('obj-m += sm6225-adc')[0] +
                              'obj-m += sm6225-adc-hwmon.o drivers/soundwire/ sound/soc/qcom/qdsp6/ drivers/tty/serial/\n')
    symbols = {l[1]:l for r in (headers/'Module.symvers').read_text().splitlines() if (l:=r.split())}
    observed = {}
    for sub in ('mods','drivers/ufs/host','drivers/ufs/core','drivers/misc','qcom','.',
                'drivers/bluetooth','net/bluetooth'):
        folder = work/sub
        opts = ['KCFLAGS=-fno-inline-functions-called-once'] if sub=='mods' else []
        run('nice','-n','10','make','-s','-j3','-C',headers,'M='+str(folder),
            'CC=aarch64-linux-gnu-gcc',*opts,'modules')
        for line in (folder/'Module.symvers').read_text().splitlines():
            parts = line.split()
            if parts:
                observed[parts[1]]=parts
                if parts[1] in symbols:
                    ref=symbols[parts[1]]
                    require((ref[0],ref[3:])==(parts[0],parts[3:]),'export changed: '+parts[1])
    result={}
    for p in sorted(work.rglob('*.ko')):
        run(os.environ.get('CROSS_COMPILE','')+'strip','--strip-debug',p)
        name=run('modinfo','-F','name',p)
        version=run('modinfo','-F','srcversion',p)
        require(name in EXPECTED and name not in result, 'unexpected module '+name)
        require(run('modinfo','-F','vermagic',p).split()[0]==release,'wrong ABI '+name)
        for row in run('modprobe','--show-modversions',p).splitlines():
            crc,sym=row.split()
            reference=symbols.get(sym) or observed.get(sym)
            require(reference and int(crc,16)==int(reference[0],16),'invalid import '+sym)
        print(name,version,'ok' if EXPECTED[name]==version else 'DIFFERENT',flush=True)
        result[name]=p
    require(result.keys()==EXPECTED.keys(),'incomplete drivers')
    for name,p in result.items():
        require(run('modinfo','-F','srcversion',p)==EXPECTED[name], 'source identity '+name)
    return result

if __name__ == "__main__":
    base = Path(__file__).resolve().parent
    out = base / 'out'
    out.mkdir(mode=0o755)
    modules = compile_set(sys.argv[1],base/'source.tar.gz',base/'objects')
    for module in modules.values():
        shutil.copyfile(module,out/module.name)
