use rspirv::binary::{Assemble, Disassemble};
use rspirv::spirv;

fn main() {
    let mut b = rspirv::dr::Builder::new();
    b.set_version(1, 3);
    b.capability(spirv::Capability::Shader);
    b.memory_model(spirv::AddressingModel::Logical, spirv::MemoryModel::GLSL450);
    let void = b.type_void();
    let function = b.type_function(void, vec![]);
    let main = b.begin_function(void, None, spirv::FunctionControl::NONE, function).unwrap();
    b.begin_block(None).unwrap();
    b.ret().unwrap();
    b.end_function().unwrap();
    b.entry_point(spirv::ExecutionModel::GLCompute, main, "main", vec![]);
    b.execution_mode(main, spirv::ExecutionMode::LocalSize, vec![8, 8, 1]);
    let words = b.module().assemble();
    println!("{words:?}");
    let module = rspirv::dr::load_words(&words).unwrap();
    println!("{}", module.disassemble());
    println!("{}", rspirv::dr::load_words([1u32, 2, 3]).is_err());
}
