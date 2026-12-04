"""Compare the built-in simulator with closed-form answers; prints the error of each case.

usage: python bench/sim_accuracy.py [path/to/tinyeda]   (default: target/release/tinyeda)
"""
import shutil
import atexit
import csv
import math
import os
import subprocess
import sys
import tempfile

ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
B = sys.argv[1] if len(sys.argv) > 1 else os.path.join(ROOT, "target", "release", "tinyeda.exe" if os.name == "nt" else "tinyeda")
TMP = tempfile.mkdtemp(prefix="tinyeda-sim-")
atexit.register(shutil.rmtree, TMP, ignore_errors=True)  # do not leave the outputs in the temp folder
EDA = os.path.join(TMP, "case.eda")
CSV = os.path.join(TMP, "case.csv")
def run(src):
    with open(EDA, 'w') as fh:
        fh.write(src)
    r = subprocess.run([B, 'sim', EDA, '-o', CSV], capture_output=True, text=True)
    assert r.returncode == 0, r.stderr
    with open(CSV) as fh:
        rows = list(csv.reader(fh))
    h=rows[0]; data=[[float(x) for x in r] for r in rows[1:]]
    return h,data
def col(h,d,n): i=h.index(n); return [r[0] for r in d],[r[i] for r in d]
res={}
h,d=run("V1 = V(5)\nR1 = R(1k)\nC1 = C(1u)\nIN ~ V1 ~ GND\nIN ~ R1 ~ OUT ~ C1 ~ GND\nsim tran 5m step=10u ic=0\nprobe OUT\n")
t,v=col(h,d,'V(OUT)')
e=max(abs(vv-5*(1-math.exp(-tt/1e-3))) for tt,vv in zip(t,v)); res['RC max err % of 5V']=e/5*100
h,d=run("V1 = V(5)\nR1 = R(10)\nL1 = L(1m)\nIN ~ V1 ~ GND\nIN ~ R1 ~ X ~ L1 ~ GND\nsim tran 500u step=1u ic=0\nprobe I(L1)\n")
t,v=col(h,d,'I(L1)')
e=max(abs(vv-0.5*(1-math.exp(-tt/1e-4))) for tt,vv in zip(t,v)); res['RL max err % of 0.5A']=e/0.5*100
h,d=run('V1 = V(pulse="0 1 0 1n 1n 1 0")\nR1 = R(0.1)\nL1 = L(10u)\nC1 = C(1u)\nIN ~ V1 ~ GND\nIN ~ R1 ~ X ~ L1 ~ OUT ~ C1 ~ GND\nsim tran 200u step=50n ic=0\nprobe OUT\n')
t,v=col(h,d,'V(OUT)')
ups=[]
for k in range(1,len(v)):
    if v[k-1]<1<=v[k]:
        # linear interpolation
        f=(1-v[k-1])/(v[k]-v[k-1]); ups.append(t[k-1]+f*(t[k]-t[k-1]))
per=(ups[-1]-ups[0])/(len(ups)-1); f0=1/(2*math.pi*math.sqrt(10e-6*1e-6))
# damped frequency
R,L,C=0.1,10e-6,1e-6; wd=math.sqrt(1/(L*C)-(R/(2*L))**2)/(2*math.pi)
res['LC freq err % vs f0']=(1/per-f0)/f0*100; res['LC freq err % vs damped']=(1/per-wd)/wd*100
src="V1 = V(5)\nVCC ~ V1 ~ GND\nU1 = NE555()\nU1.VCC ~ VCC\nU1.RESET ~ VCC\nU1.GND ~ GND\nRA = R(10k)\nRB = R(47k)\nCT = C(1u)\nCC = C(10n)\nRL = R(1k)\nVCC ~ RA ~ DIS ~ RB ~ THR\nU1.DIS ~ DIS\nU1.THR ~ THR\nU1.TRIG ~ THR\nTHR ~ CT ~ GND\nU1.CTRL ~ CC ~ GND\nU1.OUT ~ OUT ~ RL ~ GND\nsim tran 600m step=20u ic=0\nprobe OUT THR\n"
h,d=run(src); t,v=col(h,d,'V(OUT)')
r=[t[k] for k in range(1,len(v)) if v[k-1]<1.5<=v[k]]
per=(r[-1]-r[1])/(len(r)-2); want=math.log(2)*(10e3+2*47e3)*1e-6
res['555 period err % vs ln2(RA+2RB)C']=(per-want)/want*100
h,d=run("V1 = V(5)\nR1 = R(1k)\nD1 = D()\nIN ~ V1 ~ GND\nIN ~ R1 ~ A ~ D1 ~ GND\nsim op\nprobe A I(R1)\n")
va=d[0][1]; i=d[0][2]; idd=1e-14*(math.exp(va/0.025852)-1); res['diode KCL rel err %']=(idd-i)/i*100
# AC sweeps: RC low-pass and the Sallen-Key example against their transfer functions
import cmath
def ac_err(h, d, sig, H):
    i, j = h.index(sig + ' dB'), h.index(sig + ' deg')
    edb = eph = 0.0
    for r in d:
        w = 2 * math.pi * r[0]
        z = H(w)
        ph = math.degrees(cmath.phase(z))
        while ph - r[j] > 180: ph -= 360
        while ph - r[j] < -180: ph += 360
        edb = max(edb, abs(20 * math.log10(abs(z)) - r[i])); eph = max(eph, abs(ph - r[j]))
    return edb, eph
h,d=run("V1 = V(0, ac=1)\nR1 = R(1k)\nC1 = C(1u)\nIN ~ V1 ~ GND\nIN ~ R1 ~ OUT ~ C1 ~ GND\nsim ac 1 100k points=25\nprobe OUT\n")
res['AC RC max err dB'], res['AC RC max err deg'] = ac_err(h, d, 'V(OUT)', lambda w: 1 / (1 + 1j * w * 1e-3))
with open(os.path.join(ROOT, 'examples', 'sallen-key.eda')) as fh:
    sk = fh.read()
sk = sk.replace('sim tran 5m step=2u\n', '')
h,d=run(sk)
R1=R2=11e3; C1=20e-9; C2=10e-9
res['AC Sallen-Key max err dB'], res['AC Sallen-Key max err deg'] = ac_err(h, d, 'V(OUT)', lambda w: 1 / (1 - w*w*R1*R2*C1*C2 + 1j*w*C2*(R1+R2)))
for k, v in res.items():
    print(f"{k}: {v:.6f}")
