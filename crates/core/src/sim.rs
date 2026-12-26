//! 功能级逐拍仿真。
//!
//! 与 `physical::sim` 不同，这里直接跑语义阶段生成的网表：`Value` 是定宽信号，
//! `Gate` 是字级操作，`Op::Dff` 保存寄存器状态。它不关心红石延迟，只回答
//! “给这些输入、打这么多拍，输出是什么”，用于 Studio 的波形面板。
//!
//! 约定：
//! * 组合逻辑按需递归求值，结果按值节点缓存；
//! * `Op::Dff` 的 `args = [d, clk]`，输出取内部状态；
//! * `tick()` 完成一个完整时钟周期：clk 0 → 1 的上升沿更新所有 DFF；
//! * 复位优先于 D，`active_low` 表示低电平有效；
//! * 没有 DFF 的设计 `tick()` 等同于一次组合求值。

use std::collections::BTreeMap;

use crate::ir::{Direction, Driver, Gate, Netlist, Op};

pub struct Simulator<'a> {
    net: &'a Netlist,
    values: Vec<u128>,
    state: Vec<u128>,
    clock: Option<usize>,
}

impl<'a> Simulator<'a> {
    pub fn new(net: &'a Netlist) -> Self {
        let clock = net
            .ports
            .iter()
            .find(|port| {
                port.dir == Direction::Input && (port.name == "clk" || port.name == "clock")
            })
            .map(|port| port.value);
        Simulator {
            net,
            values: vec![0; net.values.len()],
            state: vec![0; net.gates.len()],
            clock,
        }
    }

    pub fn is_sequential(&self) -> bool {
        self.net.dff_count() > 0
    }

    pub fn clock_name(&self) -> Option<&str> {
        self.clock.and_then(|id| {
            self.net
                .ports
                .iter()
                .find(|port| port.value == id)
                .map(|port| port.name.as_str())
        })
    }

    /// 清空所有寄存器与输入，回到全 0 状态。
    pub fn reset(&mut self) {
        self.values.fill(0);
        self.state.fill(0);
    }

    /// 按端口名设置输入。未知端口返回 `false`。
    pub fn set_input(&mut self, name: &str, value: u128) -> bool {
        let Some(port) = self
            .net
            .ports
            .iter()
            .find(|port| port.dir == Direction::Input && port.name == name)
        else {
            return false;
        };
        self.values[port.value] = value & mask(port.width);
        true
    }

    pub fn input_value(&self, name: &str) -> Option<u128> {
        self.net
            .ports
            .iter()
            .find(|port| port.dir == Direction::Input && port.name == name)
            .map(|port| self.values[port.value])
    }

    /// 组合求值，返回所有输出端口的值。
    pub fn outputs(&self) -> BTreeMap<String, u128> {
        let mut memo = vec![None; self.net.values.len()];
        let mut map = BTreeMap::new();
        for port in &self.net.ports {
            if port.dir == Direction::Output {
                map.insert(port.name.clone(), self.eval(port.value, &mut memo));
            }
        }
        map
    }

    /// 推进一个完整时钟周期，返回更新后的输出。
    ///
    /// 组合设计没有寄存器，直接返回当前输出的组合求值结果。
    pub fn tick(&mut self) -> BTreeMap<String, u128> {
        if !self.is_sequential() {
            return self.outputs();
        }

        if let Some(clock) = self.clock {
            self.values[clock] = 0;
        }
        let mut memo = vec![None; self.net.values.len()];
        let mut next = self.state.clone();
        for (index, gate) in self.net.gates.iter().enumerate() {
            if gate.op != Op::Dff {
                continue;
            }
            let d = gate.args.first().copied().unwrap_or(0);
            let value = if let Some(reset) = &gate.reset {
                let signal = self.eval(reset.signal, &mut memo);
                let active = if reset.active_low {
                    signal == 0
                } else {
                    signal != 0
                };
                if active {
                    self.eval(reset.value, &mut memo)
                } else {
                    self.eval(d, &mut memo)
                }
            } else {
                self.eval(d, &mut memo)
            };
            next[index] = value & mask(gate.width);
        }
        if let Some(clock) = self.clock {
            self.values[clock] = 1;
        }
        self.state = next;
        self.outputs()
    }

    fn eval(&self, id: usize, memo: &mut [Option<u128>]) -> u128 {
        if let Some(value) = memo.get(id).copied().flatten() {
            return value;
        }
        let Some(signal) = self.net.values.get(id) else {
            return 0;
        };
        let value = match &signal.driver {
            Driver::Input => self.values.get(id).copied().unwrap_or(0),
            Driver::Const(value) => *value,
            Driver::Gate(index) => {
                let Some(gate) = self.net.gates.get(*index) else {
                    return 0;
                };
                if gate.op == Op::Dff {
                    self.state.get(*index).copied().unwrap_or(0)
                } else {
                    let args: Vec<u128> =
                        gate.args.iter().map(|arg| self.eval(*arg, memo)).collect();
                    apply(self.net, gate, &args)
                }
            }
        } & mask(signal.width);
        if let Some(slot) = memo.get_mut(id) {
            *slot = Some(value);
        }
        value
    }
}

fn mask(width: usize) -> u128 {
    if width >= 128 {
        u128::MAX
    } else {
        (1u128 << width) - 1
    }
}

fn apply(net: &Netlist, gate: &Gate, args: &[u128]) -> u128 {
    let a = args.first().copied().unwrap_or(0);
    let b = args.get(1).copied().unwrap_or(0);
    let c = args.get(2).copied().unwrap_or(0);
    let width = gate.width;
    let m = mask(width);
    let raw = match gate.op {
        Op::And => a & b,
        Op::Or => a | b,
        Op::Xor => a ^ b,
        Op::Not => !a,
        Op::Buf => a,
        Op::Nand => !(a & b),
        Op::Nor => !(a | b),
        Op::Add => a.wrapping_add(b),
        Op::Sub => a.wrapping_sub(b),
        Op::Mul => a.wrapping_mul(b),
        Op::Div => a.checked_div(b).unwrap_or(0),
        Op::Mod => a.checked_rem(b).unwrap_or(0),
        Op::Shl => {
            if b >= 128 {
                0
            } else {
                a.wrapping_shl(b as u32)
            }
        }
        Op::Shr => {
            if b >= 128 {
                0
            } else {
                a.wrapping_shr(b as u32)
            }
        }
        Op::Eq => u128::from(a == b),
        Op::Ne => u128::from(a != b),
        Op::Lt => u128::from(a < b),
        Op::Le => u128::from(a <= b),
        Op::Gt => u128::from(a > b),
        Op::Ge => u128::from(a >= b),
        Op::LogAnd => u128::from(a != 0 && b != 0),
        Op::LogOr => u128::from(a != 0 || b != 0),
        Op::LogNot => u128::from(a == 0),
        Op::Mux => {
            if a != 0 {
                b
            } else {
                c
            }
        }
        Op::Concat => {
            let mut acc = 0u128;
            for (arg, value) in gate.args.iter().zip(args) {
                let shift = net.width_of(*arg);
                acc = if shift >= 128 {
                    *value
                } else {
                    (acc << shift) | (value & mask(shift))
                };
            }
            acc
        }
        Op::Slice(hi, lo) => {
            let offset = lo as usize;
            if offset >= 128 {
                0
            } else {
                (a >> offset) & mask(hi as usize - lo as usize + 1)
            }
        }
        Op::Dff => a,
    };
    raw & m
}

/// 一条波形：每拍记录输入和输出。
#[derive(Debug, Clone)]
pub struct WaveTick {
    pub inputs: BTreeMap<String, u128>,
    pub outputs: BTreeMap<String, u128>,
}

#[derive(Debug, Clone)]
pub struct WaveTrace {
    pub sequential: bool,
    pub clock: Option<String>,
    pub ticks: Vec<WaveTick>,
}

/// 按 `stimulus` 驱动输入，运行 `ticks` 拍。
///
/// `stimulus` 的每个数组按拍取值；数组比拍数短时，后续拍沿用最后一个值
/// （数组为空则保持 0）。时钟端口由仿真器自动翻转，不接受手动激励。
pub fn run(net: &Netlist, ticks: usize, stimulus: &BTreeMap<String, Vec<u128>>) -> WaveTrace {
    let ticks = ticks.clamp(1, 256);
    let mut sim = Simulator::new(net);
    let clock_name = sim.clock_name().map(str::to_string);
    let inputs: Vec<(String, usize)> = net
        .ports
        .iter()
        .filter(|port| port.dir == Direction::Input)
        .map(|port| (port.name.clone(), port.width))
        .collect();

    let mut trace = Vec::with_capacity(ticks);
    for tick in 0..ticks {
        for (name, width) in &inputs {
            if Some(name.as_str()) == sim.clock_name() {
                continue;
            }
            let value = stimulus
                .get(name)
                .and_then(|values| values.get(tick).or_else(|| values.last()))
                .copied()
                .unwrap_or(0);
            sim.set_input(name, value & mask(*width));
        }
        let outputs = sim.tick();
        let mut input_values = BTreeMap::new();
        for (name, _) in &inputs {
            // 时钟在波形里画成 0/1 交替，比“每拍结束都停在高电平”直观。
            let value = if Some(name.as_str()) == clock_name.as_deref() {
                (tick % 2) as u128
            } else {
                sim.input_value(name).unwrap_or(0)
            };
            input_values.insert(name.clone(), value);
        }
        trace.push(WaveTick {
            inputs: input_values,
            outputs,
        });
    }

    WaveTrace {
        sequential: sim.is_sequential(),
        clock: sim.clock_name().map(str::to_string),
        ticks: trace,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compile_source;

    fn net(src: &str) -> Netlist {
        let (_, net, bag) = compile_source(src, None);
        assert!(!bag.has_errors(), "{:?}", bag.items);
        net
    }

    #[test]
    fn evaluates_a_combinational_half_adder() {
        let net = net(
            "module half(input a, input b, output sum, output carry) {\n\
             assign sum = a ^ b;\n\
             assign carry = a & b;\n\
             }",
        );
        let mut sim = Simulator::new(&net);
        for (a, b, sum, carry) in [(0, 0, 0, 0), (0, 1, 1, 0), (1, 0, 1, 0), (1, 1, 0, 1)] {
            sim.set_input("a", a);
            sim.set_input("b", b);
            let out = sim.outputs();
            assert_eq!(out["sum"], sum);
            assert_eq!(out["carry"], carry);
        }
    }

    #[test]
    fn ticks_a_dff_and_holds_value() {
        let net = net("module dff(input clk, input d, output q) {\n\
             reg r;\n\
             always @(posedge clk) { r <= d; }\n\
             assign q = r;\n\
             }");
        let mut sim = Simulator::new(&net);
        assert!(sim.is_sequential());
        sim.set_input("d", 1);
        assert_eq!(sim.tick()["q"], 1);
        sim.set_input("d", 0);
        assert_eq!(sim.tick()["q"], 0);
        assert_eq!(sim.tick()["q"], 0);
    }

    #[test]
    fn reset_has_priority_over_d() {
        let net = net("module dff(input clk, input rst_n, input d, output q) {\n\
             reg r;\n\
             always @(posedge clk or negedge rst_n) {\n\
               if (!rst_n) r <= 1'b0;\n\
               else r <= d;\n\
             }\n\
             assign q = r;\n\
             }");
        let mut sim = Simulator::new(&net);
        sim.set_input("rst_n", 0);
        sim.set_input("d", 1);
        assert_eq!(sim.tick()["q"], 0);
        sim.set_input("rst_n", 1);
        assert_eq!(sim.tick()["q"], 1);
        sim.set_input("rst_n", 0);
        assert_eq!(sim.tick()["q"], 0);
    }

    #[test]
    fn run_holds_the_last_stimulus_value() {
        let net = net("module m(input a, input b, output y) { assign y = a & b; }");
        let mut stimulus = BTreeMap::new();
        stimulus.insert("a".to_string(), vec![1]);
        stimulus.insert("b".to_string(), vec![0, 1]);
        let trace = run(&net, 3, &stimulus);
        assert_eq!(trace.ticks.len(), 3);
        assert_eq!(trace.ticks[0].outputs["y"], 0);
        assert_eq!(trace.ticks[1].outputs["y"], 1);
        assert_eq!(trace.ticks[2].outputs["y"], 1);
    }
}
