//! 网表级逐 tick 仿真（M4）。
//!
//! 物理红石是异步电路，但验证时序逻辑不需要模拟每一格红石线的延迟：
//! 把每个 NAND 看作一个延迟单元，按门序号就地更新，反复推进直到网络稳定，
//! 就得到和真值表一致的时序行为。就地更新等价于承认「各条走线延迟不完全
//! 相等」，避免理想对称延迟下交叉耦合锁存器永远在 `(0,0)` / `(1,1)` 之间
//! 翻转的假振荡。
//!
//! * 组合网表：设置输入后很快稳定；
//! * 锁存器 / 触发器：时钟电平控制透明性，稳定点就是锁存状态；
//! * 反馈环振荡（例如把奇数个反相器首尾相连）：超过上限仍未稳定，报
//!   [`SimError::Unstable`]，不假装成功。
//!
//! 这个模型用于快速回归和波形导出；逐 tick 的红石延迟与竞争仍由 harness
//! 在 Minecraft 里实测裁决。

use super::build::{NandNetlist, Signal};

/// 仿真错误。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SimError {
    /// 端口名或位号不存在。
    UnknownInput { name: String, bit: usize },
    /// 输出端口名或位号不存在。
    UnknownOutput { name: String, bit: usize },
    /// 网络在给定拍数内没有稳定（可能是振荡环）。
    Unstable { ticks: usize },
}

impl std::fmt::Display for SimError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            SimError::UnknownInput { name, bit } => write!(f, "未知输入 {name}[{bit}]"),
            SimError::UnknownOutput { name, bit } => write!(f, "未知输出 {name}[{bit}]"),
            SimError::Unstable { ticks } => write!(f, "网络在 {ticks} 拍内未稳定"),
        }
    }
}

impl std::error::Error for SimError {}

/// 逐 tick 仿真器。
#[derive(Debug, Clone)]
pub struct Simulator<'a> {
    net: &'a NandNetlist,
    inputs: Vec<bool>,
    values: Vec<bool>,
}

impl<'a> Simulator<'a> {
    /// 从全 0 状态开始。上电初值未知的真实电路需要先给复位序列。
    pub fn new(net: &'a NandNetlist) -> Self {
        Self {
            net,
            inputs: vec![false; net.inputs.len()],
            values: vec![false; net.gates.len()],
        }
    }

    pub fn inputs(&self) -> &[bool] {
        &self.inputs
    }

    pub fn values(&self) -> &[bool] {
        &self.values
    }

    fn input_index(&self, name: &str, bit: usize) -> Result<usize, SimError> {
        self.net
            .inputs
            .iter()
            .position(|p| p.name == name && p.bit == bit)
            .ok_or_else(|| SimError::UnknownInput {
                name: name.to_string(),
                bit,
            })
    }

    fn output_signal(&self, name: &str, bit: usize) -> Result<Signal, SimError> {
        self.net
            .outputs
            .iter()
            .find(|p| p.name == name && p.bit == bit)
            .map(|p| p.signal)
            .ok_or_else(|| SimError::UnknownOutput {
                name: name.to_string(),
                bit,
            })
    }

    /// 立即写入一个输入位（不推进时间）。
    pub fn set_input(&mut self, name: &str, bit: usize, value: bool) -> Result<(), SimError> {
        let index = self.input_index(name, bit)?;
        self.inputs[index] = value;
        Ok(())
    }

    /// 读取一个输出位。
    pub fn read_output(&self, name: &str, bit: usize) -> Result<bool, SimError> {
        let signal = self.output_signal(name, bit)?;
        Ok(self.eval(signal))
    }

    /// 读取一组输出（顺序与网表输出一致）。
    pub fn read_outputs(&self) -> Vec<bool> {
        self.net
            .outputs
            .iter()
            .map(|p| self.eval(p.signal))
            .collect()
    }

    fn eval(&self, signal: Signal) -> bool {
        match signal {
            Signal::Const(v) => v,
            Signal::Input(i) => self.inputs[i],
            Signal::Gate(g) => self.values[g],
        }
    }

    /// 推进一拍：按门序号就地更新，返回是否有门状态改变。
    ///
    /// 就地更新模拟走线延迟不均，让交叉耦合锁存器有确定的稳定点；纯组合
    /// 网络也会在这一拍内传播完（真实红石需要若干 tick，由 harness 验证）。
    pub fn tick(&mut self) -> bool {
        let mut changed = false;
        for i in 0..self.net.gates.len() {
            let gate = &self.net.gates[i];
            let a = self.eval(gate.a);
            let b = self.eval(gate.b);
            let value = !(a && b);
            if self.values[i] != value {
                self.values[i] = value;
                changed = true;
            }
        }
        changed
    }

    /// 反复推进直到稳定，返回用掉的拍数。
    pub fn settle(&mut self, max_ticks: usize) -> Result<usize, SimError> {
        for tick in 0..max_ticks {
            if !self.tick() {
                return Ok(tick + 1);
            }
        }
        Err(SimError::Unstable { ticks: max_ticks })
    }

    /// 设置输入并推进到稳定。返回本次用掉的拍数。
    pub fn apply(
        &mut self,
        name: &str,
        bit: usize,
        value: bool,
        max_ticks: usize,
    ) -> Result<usize, SimError> {
        self.set_input(name, bit, value)?;
        self.settle(max_ticks)
    }

    /// 逐拍记录一组输出，用于波形导出。第一行是当前（未推进）的状态。
    pub fn trace(
        &mut self,
        ticks: usize,
        outputs: &[(&str, usize)],
    ) -> Result<Vec<Vec<bool>>, SimError> {
        let mut frames = Vec::with_capacity(ticks + 1);
        let sample = |sim: &Simulator<'a>| -> Result<Vec<bool>, SimError> {
            outputs
                .iter()
                .map(|(name, bit)| sim.read_output(name, *bit))
                .collect()
        };
        frames.push(sample(self)?);
        for _ in 0..ticks {
            self.tick();
            frames.push(sample(self)?);
        }
        Ok(frames)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bitblast::blast;
    use crate::physical::build::lower_to_nand;

    fn net_of(src: &str) -> NandNetlist {
        let (_, net, mut bag) = crate::compile_source(src, None);
        assert!(!bag.has_errors(), "{:?}", bag.items);
        let design = blast(&net, &mut bag);
        assert!(!bag.has_errors(), "{:?}", bag.items);
        lower_to_nand(&design).expect("lower")
    }

    fn settle_all(sim: &mut Simulator<'_>, name: &str, bit: usize, value: bool) {
        sim.apply(name, bit, value, 128).expect("settle");
    }

    #[test]
    fn combinational_xor_matches_truth_table() {
        let net = net_of("module m(input a, input b, output y) { assign y = a ^ b; }");
        let mut sim = Simulator::new(&net);
        for a in [false, true] {
            for b in [false, true] {
                settle_all(&mut sim, "a", 0, a);
                settle_all(&mut sim, "b", 0, b);
                assert_eq!(sim.read_output("y", 0).unwrap(), a ^ b, "a={a} b={b}");
            }
        }
    }

    #[test]
    fn dff_captures_on_rising_edge_only() {
        let net = net_of(
            "module m(input d, input clk, output q) { reg r; always @(posedge clk) { r <= d; } assign q = r; }",
        );
        let mut sim = Simulator::new(&net);

        // 上电状态未知：先用一个上升沿明确锁存 0。
        settle_all(&mut sim, "clk", 0, false);
        settle_all(&mut sim, "d", 0, false);
        settle_all(&mut sim, "clk", 0, true);
        assert!(!sim.read_output("q", 0).unwrap());

        // 时钟低时改变 D，输出不动。
        settle_all(&mut sim, "clk", 0, false);
        settle_all(&mut sim, "d", 0, true);
        assert!(!sim.read_output("q", 0).unwrap());
        settle_all(&mut sim, "d", 0, false);
        assert!(!sim.read_output("q", 0).unwrap());

        // 上升沿锁存 D=1，之后时钟低、D 变化都不影响。
        settle_all(&mut sim, "d", 0, true);
        settle_all(&mut sim, "clk", 0, true);
        assert!(sim.read_output("q", 0).unwrap());
        settle_all(&mut sim, "clk", 0, false);
        settle_all(&mut sim, "d", 0, false);
        assert!(sim.read_output("q", 0).unwrap());
        settle_all(&mut sim, "d", 0, true);
        assert!(sim.read_output("q", 0).unwrap());

        // 下一个上升沿捕捉 1。
        settle_all(&mut sim, "clk", 0, true);
        assert!(sim.read_output("q", 0).unwrap());
    }

    #[test]
    fn asynchronous_reset_clears_state_even_with_clock_high() {
        let net = net_of(
            "module m(input d, input clk, input rst_n, output q) {
                reg r;
                always @(posedge clk or negedge rst_n) { if (!rst_n) r <= 1'b0; else r <= d; }
                assign q = r;
            }",
        );
        let mut sim = Simulator::new(&net);
        settle_all(&mut sim, "rst_n", 0, true);
        settle_all(&mut sim, "clk", 0, false);
        settle_all(&mut sim, "d", 0, true);
        settle_all(&mut sim, "clk", 0, true);
        assert!(sim.read_output("q", 0).unwrap());

        // 时钟保持高，异步复位也必须立刻清零。
        settle_all(&mut sim, "rst_n", 0, false);
        assert!(!sim.read_output("q", 0).unwrap());

        // 释放复位后 q 保持 0，不会把旧值放出来。
        settle_all(&mut sim, "rst_n", 0, true);
        assert!(!sim.read_output("q", 0).unwrap());
    }

    #[test]
    fn inverter_ring_is_reported_as_unstable() {
        let net = NandNetlist {
            name: "ring".into(),
            inputs: vec![],
            outputs: vec![],
            gates: vec![super::super::build::NandGate {
                a: Signal::Gate(0),
                b: Signal::Gate(0),
            }],
            sequential: true,
        };
        let mut sim = Simulator::new(&net);
        assert!(matches!(
            sim.settle(16),
            Err(SimError::Unstable { ticks: 16 })
        ));
    }
}
