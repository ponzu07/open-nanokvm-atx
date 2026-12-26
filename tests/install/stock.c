// SPDX-License-Identifier: GPL-2.0
/*
 * 純正のカーネルの代わり。導入のプログラムが純正のカーネルから使うもの、/proc/lt6911_infoの
 * 2つのファイルと、/dev/memだけがある。
 *
 * /dev/memからは、次に起動する側を決めるレジスターだけを割り当てられる。本物と同じく、ビットを
 * 立てる番地と落とす番地が別にある。割り当てたように見せて、読み書きのたびにmem_fault()を呼ばせ、
 * 命令の代わりをする。
 */

#include <linux/io.h>
#include <linux/miscdevice.h>
#include <linux/mm.h>
#include <linux/proc_fs.h>
#include <linux/ptrace.h>
#include <linux/sched/task_stack.h>
#include <linux/seq_file.h>
#include <linux/uaccess.h>

#define SOC		0xa0000000UL	/* tests/board/kernel/board.dtsのrangesと同じ */
#define REGISTERS	0x02390000UL
#define VALUE		0x24
#define SET		0x28
#define CLEAR		0x2c

static void __iomem *registers;

static vm_fault_t mem_fault(struct vm_fault *vmf)
{
	struct pt_regs *regs = current_pt_regs();
	u32 value = readl(registers + VALUE), bits, instruction;
	unsigned long at = vmf->real_address & ~PAGE_MASK;

	/* 32bitのLDRかSTRだけ。どちらも、下の5ビットがレジスターの番号 */
	if (copy_from_user_nofault(&instruction, (void __user *)regs->pc, sizeof(instruction)) ||
	    (instruction & 0xfe000000) != 0xb8000000)
		return VM_FAULT_SIGBUS;
	bits = pt_regs_read_reg(regs, instruction & 31);
	if (vmf->flags & FAULT_FLAG_WRITE && at == SET)
		writel(value | bits, registers + VALUE);
	else if (vmf->flags & FAULT_FLAG_WRITE && at == CLEAR)
		writel(value & ~bits, registers + VALUE);
	else if (!(vmf->flags & FAULT_FLAG_WRITE) && at == VALUE)
		pt_regs_write_reg(regs, instruction & 31, value);
	else
		return VM_FAULT_SIGBUS;
	regs->pc += 4;
	return VM_FAULT_NOPAGE;
}

static const struct vm_operations_struct mem_vm_ops = { .fault = mem_fault };

static int mem_mmap(struct file *file, struct vm_area_struct *vma)
{
	if (vma->vm_pgoff != REGISTERS >> PAGE_SHIFT || vma_pages(vma) != 1)
		return -EINVAL;
	vm_flags_set(vma, VM_IO | VM_DONTEXPAND);
	vma->vm_ops = &mem_vm_ops;
	return 0;
}

static ssize_t mem_read(struct file *file, char __user *to, size_t size, loff_t *at)
{
	void *memory = memremap(*at, size, MEMREMAP_WB);
	unsigned long left;

	if (!memory)
		return -EFAULT;
	left = copy_to_user(to, memory, size);
	memunmap(memory);
	if (left)
		return -EFAULT;
	*at += size;
	return size;
}

static const struct file_operations mem_fops = {
	.owner = THIS_MODULE,
	.read = mem_read,
	.mmap = mem_mmap,
	.llseek = default_llseek,
};

static struct miscdevice mem = {
	.minor = MISC_DYNAMIC_MINOR,
	.name = "mem",
	.mode = 0600,
	.fops = &mem_fops,
};

static int text_show(struct seq_file *m, void *unused)
{
	seq_puts(m, m->private);
	return 0;
}

static int __init stock_init(void)
{
	struct proc_dir_entry *directory = proc_mkdir("lt6911_info", NULL);

	proc_create_single_data("chip_id", 0444, directory, text_show, "lt6911uxc\n");
	proc_create_single_data("version", 0444, directory, text_show, "NanoKVM-Pro(ATX-00000000)\n");
	registers = ioremap(SOC + REGISTERS, PAGE_SIZE);
	return misc_register(&mem);
}
device_initcall(stock_init);
